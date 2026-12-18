//! An unknown property or a value of another form is ignored, as Mermaid
//! ignores it.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;
use std::ops::RangeInclusive;
use weavon_ast::slicing::EditExt as _;

const MAX_VALUE_LEN: usize = 64;

const MAX_ENTRIES: usize = 1024;

const MAX_NODE_CLASSES: usize = 32;

const COLOR_NAMES: &str = "aliceblue antiquewhite aqua aquamarine azure beige bisque black \
blanchedalmond blue blueviolet brown burlywood cadetblue chartreuse chocolate coral \
cornflowerblue cornsilk crimson cyan darkblue darkcyan darkgoldenrod darkgray darkgreen \
darkgrey darkkhaki darkmagenta darkolivegreen darkorange darkorchid darkred darksalmon \
darkseagreen darkslateblue darkslategray darkslategrey darkturquoise darkviolet deeppink \
deepskyblue dimgray dimgrey dodgerblue firebrick floralwhite forestgreen fuchsia gainsboro \
ghostwhite gold goldenrod gray green greenyellow grey honeydew hotpink indianred indigo \
ivory khaki lavender lavenderblush lawngreen lemonchiffon lightblue lightcoral lightcyan \
lightgoldenrodyellow lightgray lightgreen lightgrey lightpink lightsalmon lightseagreen \
lightskyblue lightslategray lightslategrey lightsteelblue lightyellow lime limegreen linen \
magenta maroon mediumaquamarine mediumblue mediumorchid mediumpurple mediumseagreen \
mediumslateblue mediumspringgreen mediumturquoise mediumvioletred midnightblue mintcream \
mistyrose moccasin navajowhite navy oldlace olive olivedrab orange orangered orchid \
palegoldenrod palegreen paleturquoise palevioletred papayawhip peachpuff peru pink plum \
powderblue purple rebeccapurple red rosybrown royalblue saddlebrown salmon sandybrown \
seagreen seashell sienna silver skyblue slateblue slategray slategrey snow springgreen \
steelblue tan teal thistle tomato turquoise violet wheat white whitesmoke yellow \
yellowgreen";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Value(String);

impl std::ops::Deref for Value {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy)]
pub(super) enum Property {
    Fill,
    Stroke,
    Color,
    StrokeWidth,
    Dasharray,
    FontWeight,
    FontStyle,
    FontSize,
    Opacity,
}

use Property::*;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Style([Option<Value>; 9]);

impl Style {
    pub(crate) const EMPTY: Style = Style([const { None }; 9]);

    pub(super) fn get(&self, property: Property) -> Option<&str> {
        self.0[property as usize].as_deref()
    }

    pub(crate) fn parse(properties: &str) -> Style {
        let mut style = Style::EMPTY;
        for part in properties.split(',') {
            let Some((name, value)) = part.split_once(':') else {
                continue;
            };
            let (name, value) = (name.trim(), value.trim());
            weavon_ast::match_name! { name,
                "fill" => style.0[Fill as usize] = color(value),
                "stroke" => style.0[Stroke as usize] = color(value),
                "color" => style.0[Color as usize] = color(value),
                "stroke-width" => style.0[StrokeWidth as usize] = number(value, 0.0..=20.0),
                "stroke-dasharray" => style.0[Dasharray as usize] = dasharray(value),
                "font-weight" => style.0[FontWeight as usize] = font_weight(value),
                "font-style" => style.0[FontStyle as usize] = font_style(value),
                "font-size" => style.0[FontSize as usize] = number(value, 4.0..=32.0),
                "opacity" => style.0[Opacity as usize] = number(value, 0.0..=1.0),
                _ => {}
            }
        }
        style
    }

    pub(crate) fn over(&self, higher: &Style) -> Style {
        Style(std::array::from_fn(|i| {
            higher.0[i].as_ref().or(self.0[i].as_ref()).cloned()
        }))
    }
}

fn color(value: &str) -> Option<Value> {
    if value.len() > MAX_VALUE_LEN {
        return None;
    }
    let allowed = value == "none"
        || hex_color(value)
        || COLOR_NAMES.split_whitespace().any(|name| name == value);
    allowed.then(|| Value(value.to_owned()))
}

fn hex_color(value: &str) -> bool {
    let Some(digits) = value.strip_prefix('#') else {
        return false;
    };
    matches!(digits.len(), 3 | 6 | 8) && digits.chars().all(|c| c.is_ascii_hexdigit())
}

fn number(value: &str, range: RangeInclusive<f64>) -> Option<Value> {
    if value.len() > MAX_VALUE_LEN {
        return None;
    }
    let text = value.strip_suffix("px").unwrap_or(value).trim();
    let parsed: f64 = text.parse().ok()?;
    range
        .contains(&parsed)
        .then(|| Value(super::svg::num(parsed)))
}

fn dasharray(value: &str) -> Option<Value> {
    if value.len() > MAX_VALUE_LEN {
        return None;
    }
    let parts = value
        .split([' ', ','])
        .filter(|part| !part.is_empty())
        .map(|part| number(part, 0.0..=100.0).map(|number| number.0))
        .collect::<Option<Vec<_>>>()?;
    (1..=8)
        .contains(&parts.len())
        .then(|| Value(parts.join(" ")))
}

fn font_weight(value: &str) -> Option<Value> {
    let ok = matches!(value, "normal" | "bold")
        || weavon_ast::is_name!(
            value,
            "100" | "200" | "300" | "400" | "500" | "600" | "700" | "800" | "900"
        );
    ok.then(|| Value(value.to_owned()))
}

fn font_style(value: &str) -> Option<Value> {
    matches!(value, "normal" | "italic").then(|| Value(value.to_owned()))
}

fn is_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_VALUE_LEN
}

#[derive(Debug, Default, Clone)]
struct Capped<K, V> {
    indices: HashMap<K, usize>,
    values: Vec<V>,
}

impl<K: Eq + Hash, V: Default> Capped<K, V> {
    fn get<Q: Eq + Hash + ?Sized>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
    {
        self.values.get(*self.indices.get(key)?)
    }

    fn entry(&mut self, key: K) -> Option<&mut V> {
        let index = match self.indices.entry(key) {
            std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                if self.values.len() >= MAX_ENTRIES {
                    return None;
                }
                let index = self.values.len();
                entry.insert(index);
                self.values.push(V::default());
                index
            }
        };
        self.values.get_mut(index)
    }
}

#[derive(Debug, Default, Clone)]
pub(crate) struct StyleMap {
    classes: Capped<String, Style>,
    node_direct: Capped<String, Style>,
    node_classes: Capped<String, Vec<String>>,
    edge_direct: Capped<usize, Style>,
    edge_default: Option<Style>,
}

impl StyleMap {
    pub(crate) fn class_def(&mut self, rest: &str) {
        let rest = rest.trim();
        let Some((name, properties)) = rest.split_once(char::is_whitespace) else {
            return;
        };
        let name = name.trim();
        if !is_name(name) {
            return;
        }
        if let Some(class) = self.classes.entry(name.to_owned()) {
            *class = Style::parse(properties);
        }
    }

    pub(crate) fn assign_class(&mut self, rest: &str) {
        let rest = rest.trim();
        let Some((ids, name)) = rest.rsplit_once(char::is_whitespace) else {
            return;
        };
        let name = name.trim();
        for id in ids.split(',').map(str::trim) {
            self.inline_class(id, name);
        }
    }

    pub(crate) fn inline_class(&mut self, id: &str, class: &str) {
        if !is_name(id) || !is_name(class) {
            return;
        }
        let Some(classes) = self.node_classes.entry(id.to_owned()) else {
            return;
        };
        if let Some(at) = classes.iter().position(|known| known == class) {
            classes.remove_at(at);
        } else if classes.len() >= MAX_NODE_CLASSES {
            return;
        }
        classes.push(class.to_owned());
    }

    pub(crate) fn direct(&mut self, rest: &str) {
        let rest = rest.trim();
        let Some((id, properties)) = rest.split_once(char::is_whitespace) else {
            return;
        };
        let id = id.trim();
        if !is_name(id) {
            return;
        }
        let style = Style::parse(properties);
        if let Some(entry) = self.node_direct.entry(id.to_owned()) {
            *entry = entry.over(&style);
        }
    }

    pub(crate) fn link(&mut self, rest: &str) {
        let rest = rest.trim();
        let Some((index, properties)) = rest.split_once(char::is_whitespace) else {
            return;
        };
        let style = Style::parse(properties);
        if index.trim() == "default" {
            let base = self.edge_default.clone().unwrap_or_default();
            self.edge_default = Some(base.over(&style));
        } else if let Ok(index) = index.trim().parse::<usize>()
            && let Some(entry) = self.edge_direct.entry(index)
        {
            *entry = entry.over(&style);
        }
    }

    pub(crate) fn resolve(&self, ids: &HashMap<String, usize>, node_count: usize) -> Vec<Style> {
        let mut nodes = vec![Style::EMPTY; node_count];
        for (name, &index) in ids {
            let mut style = Style::EMPTY;
            if let Some(classes) = self.node_classes.get(name) {
                for class in classes {
                    if let Some(class_style) = self.classes.get(class) {
                        style = style.over(class_style);
                    }
                }
            }
            if let Some(direct) = self.node_direct.get(name) {
                style = style.over(direct);
            }
            if let Some(slot) = nodes.get_mut(index) {
                *slot = style;
            }
        }
        nodes
    }

    pub(crate) fn edge(&self, index: usize) -> Style {
        let base = self.edge_default.clone().unwrap_or_default();
        match self.edge_direct.get(&index) {
            Some(direct) => base.over(direct),
            None => base,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_color_is_a_hex_value_or_a_name() {
        assert_eq!(color("#f96").as_deref(), Some("#f96"));
        assert_eq!(color("#FF9966").as_deref(), Some("#FF9966"));
        assert_eq!(color("#ff9966cc").as_deref(), Some("#ff9966cc"));
        assert_eq!(color("steelblue").as_deref(), Some("steelblue"));
        assert_eq!(color("none").as_deref(), Some("none"));
        assert_eq!(color("#ff"), None);
        assert_eq!(color("notacolor"), None);
        assert_eq!(color("url(#x)"), None);
        assert_eq!(color("javascript:alert(1)"), None);
    }

    #[test]
    fn only_allowed_properties_pass() {
        let style = Style::parse(
            "fill:#f96, stroke:#333, color:white, stroke-width:2px, stroke-dasharray:4 2, \
             font-weight:bold, font-style:italic, font-size:12px, opacity:0.5, width:4",
        );
        assert_eq!(style.get(Fill), Some("#f96"));
        assert_eq!(style.get(Stroke), Some("#333"));
        assert_eq!(style.get(Color), Some("white"));
        assert_eq!(style.get(StrokeWidth), Some("2"));
        assert_eq!(style.get(Dasharray), Some("4 2"));
        assert_eq!(style.get(FontWeight), Some("bold"));
        assert_eq!(style.get(FontStyle), Some("italic"));
        assert_eq!(style.get(FontSize), Some("12"));
        assert_eq!(style.get(Opacity), Some("0.5"));
    }

    #[test]
    fn a_value_of_the_wrong_form_is_left_out() {
        let style = Style::parse(
            "stroke-width:-1, stroke-dasharray:1 2 3 4 5 6 7 8 9, font-weight:heavy, \
             font-style:oblique, font-size:100, opacity:2",
        );
        assert_eq!(style, Style::EMPTY);
    }

    #[test]
    fn a_later_class_and_a_direct_style_win() {
        let mut map = StyleMap::default();
        map.class_def("base fill:#111");
        map.class_def("hot fill:#222");
        map.assign_class("a hot");
        map.direct("a fill:#333");
        let mut ids = HashMap::new();
        ids.insert("a".to_owned(), 0);
        let nodes = map.resolve(&ids, 1);
        assert_eq!(nodes[0].get(Fill), Some("#333"));
    }

    #[test]
    fn an_unknown_name_adds_no_node() {
        let mut map = StyleMap::default();
        map.direct("missing fill:#333");
        let mut ids = HashMap::new();
        ids.insert("a".to_owned(), 0);
        assert_eq!(map.resolve(&ids, 1), vec![Style::EMPTY]);
    }

    #[test]
    fn crafted_statements_keep_bounded_entries() {
        let mut map = StyleMap::default();
        let ids: Vec<String> = (0..5000).map(|index| format!("n{index}")).collect();
        map.assign_class(&format!("{} hot", ids.join(",")));
        for index in 0..5000 {
            map.class_def(&format!("c{index} fill:#111"));
            map.direct(&format!("n{index} fill:#111"));
            map.link(&format!("{index} stroke:#111"));
        }
        map.assign_class(&format!("{} {}", "a,".repeat(100), "x".repeat(130_000)));
        for index in 0..100 {
            map.inline_class("n0", &format!("c{index}"));
        }
        for count in [
            map.classes.values.len(),
            map.node_direct.values.len(),
            map.node_classes.values.len(),
            map.edge_direct.values.len(),
        ] {
            assert!(count <= 1024, "{count}");
        }
        for classes in &map.node_classes.values {
            assert!(classes.len() <= 32);
        }
        assert!(map.node_classes.get("a").is_none());
    }

    #[test]
    fn a_link_style_uses_the_default_as_its_base() {
        let mut map = StyleMap::default();
        map.link("default stroke:#111");
        map.link("1 stroke:#222");
        assert_eq!(map.edge(0).get(Stroke), Some("#111"));
        assert_eq!(map.edge(1).get(Stroke), Some("#222"));
    }
}
