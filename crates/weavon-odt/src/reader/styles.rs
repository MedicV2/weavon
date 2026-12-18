//! ODF style table: paragraph styles, text styles, and list styles.
//!
//! Resolves `style:parent-style-name` chains with explicit cycle detection and
//! depth bounds so hostile style graphs cannot loop or overflow the stack.

use weavon_archive::xml::XmlElement;
use weavon_ast::{ListNumberDelim, ListNumberStyle};

use crate::ns::{FO, OFFICE, STYLE, TEXT, is_el};

/// Vertical script position from `style:text-position`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VerticalPos {
    /// Normal baseline.
    Normal,
    /// Superscript.
    Super,
    /// Subscript.
    Sub,
}

/// Text formatting properties parsed from `<style:text-properties>`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct TextProps {
    /// Bold (`fo:font-weight="bold"` or numeric >= 600).
    pub bold: bool,
    /// Italic (`fo:font-style="italic"` or `"oblique"`).
    pub italic: bool,
    /// Underline (`style:text-underline-style != "none"`).
    pub underline: bool,
    /// Strikeout (`style:text-line-through-style != "none"`).
    pub strikeout: bool,
    /// Superscript or subscript (`style:text-position`).
    pub vertical: Option<VerticalPos>,
}

/// One `<style:style>` definition.
#[derive(Debug, Clone, Default)]
pub(super) struct StyleDef {
    /// Parent style name (`style:parent-style-name`).
    pub parent: Option<String>,
    /// Optional human-readable display name (`style:display-name`).
    pub display_name: Option<String>,
    /// True when defined under `<office:automatic-styles>`.
    pub is_automatic: bool,
    /// The style names a list style. Its margin gives the list indentation.
    pub is_list_paragraph: bool,
    /// Direct text properties declared on this style.
    pub text: TextProps,
    latin_language: Option<String>,
    /// Left margin in millimeters, if explicitly specified on this style.
    pub margin_left_mm: Option<f64>,
    /// Whether `fo:margin-left` was a percentage value (treated as blockquote when > 0%).
    pub margin_left_pct: Option<f64>,
}

/// One level of a `<text:list-style>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListLevelKind {
    /// Bullet list (`<text:list-level-style-bullet>` or image).
    Bullet,
    /// Numbered list (`<text:list-level-style-number>`).
    Number {
        /// Starting value (`text:start-value`, default 1).
        start: i64,
        /// Numbering style (`style:num-format`).
        style: ListNumberStyle,
        /// Delimiter derived from `style:num-prefix` and `style:num-suffix`.
        delim: ListNumberDelim,
    },
}

/// A `<text:list-style>` mapping 1-based `text:level` to its level kind.
#[derive(Debug, Clone, Default)]
pub(super) struct ListStyle {
    /// Level definitions keyed by 1-based level (kept sorted by level).
    pub levels: Vec<(usize, ListLevelKind)>,
}

impl ListStyle {
    fn set_level(&mut self, level: usize, kind: ListLevelKind) {
        match self.levels.binary_search_by_key(&level, |(l, _)| *l) {
            Ok(idx) => self.levels[idx].1 = kind,
            Err(idx) => self.levels.insert(idx, (level, kind)),
        }
    }
}

/// Collected named and automatic styles for an ODF document.
#[derive(Debug, Clone, Default)]
pub(super) struct StyleTable {
    /// Paragraph and text styles keyed by `style:name`.
    styles: Vec<(String, StyleDef)>,
    /// List styles keyed by `style:name`.
    list_styles: Vec<(String, ListStyle)>,
    paragraph_flags: Vec<(String, ParagraphFlags)>,
}

/// Left margin threshold in millimeters for BlockQuote detection (oracle-verified: 5.5 mm).
const BLOCKQUOTE_MARGIN_MM: f64 = 5.5;

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ParagraphFlags {
    pub preformatted: bool,
    pub blockquote: bool,
}

impl StyleTable {
    /// Loads named and automatic styles, then resolves paragraph properties.
    pub(super) fn from_roots<'a>(
        roots: impl IntoIterator<Item = &'a XmlElement>,
        max_depth: usize,
    ) -> Self {
        let mut table = Self::default();
        for root in roots {
            for child in root.elements() {
                if is_el(child, OFFICE, "styles") {
                    table.load_style_container(child, false);
                } else if is_el(child, OFFICE, "automatic-styles") {
                    table.load_style_container(child, true);
                }
            }
        }
        let names: Vec<String> = table.styles.iter().map(|(k, _)| k.clone()).collect();
        table.paragraph_flags = names
            .into_iter()
            .map(|name| {
                let flags = table.resolve_paragraph_flags(&name, max_depth.max(1));
                (name, flags)
            })
            .collect();
        table
    }

    fn style_def(&self, name: &str) -> Option<&StyleDef> {
        self.styles.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    fn load_style_container(&mut self, container: &XmlElement, is_automatic: bool) {
        for child in container.elements() {
            if is_el(child, STYLE, "style") {
                if let Some(name) = child.attr(STYLE, "name") {
                    let mut def = parse_style_def(child);
                    def.is_automatic = is_automatic;
                    if let Some((_, slot)) = self.styles.iter_mut().find(|(k, _)| k == name) {
                        *slot = def;
                    } else {
                        self.styles.push((name.to_owned(), def));
                    }
                }
            } else if is_el(child, TEXT, "list-style")
                && let Some(name) = child.attr(STYLE, "name")
            {
                let ls = parse_list_style(child);
                if let Some((_, slot)) = self.list_styles.iter_mut().find(|(k, _)| k == name) {
                    *slot = ls;
                } else {
                    self.list_styles.push((name.to_owned(), ls));
                }
            }
        }
    }

    /// Returns the direct text formatting properties of `name` (Pandoc's ODT
    /// reader does not inherit `style:text-properties` across parent styles,
    /// except when checking paragraph/span direct properties).
    pub(super) fn direct_text_props(&self, name: &str) -> TextProps {
        self.style_def(name).map(|s| s.text).unwrap_or_default()
    }

    pub(super) fn latin_language(&self, name: &str, max_depth: usize) -> Option<&str> {
        let mut current = name;
        for _ in 0..=max_depth {
            let style = self.style_def(current)?;
            if let Some(tag) = style.latin_language.as_deref() {
                return (!tag.is_empty()).then_some(tag);
            }
            current = style.parent.as_deref()?;
        }
        None
    }

    /// Returns `true` if `name` is an inline code style (`Source_20_Text` or `Source_Text`).
    pub(super) fn is_inline_code(&self, name: &str) -> bool {
        matches!(name, "Source_20_Text" | "Source_Text")
    }

    /// Returns the named style for `custom-style` under `+styles`, resolving
    /// through automatic styles to the first named style (skipping `Standard`).
    pub(super) fn custom_style_name(&self, name: &str, max_depth: usize) -> Option<String> {
        let mut seen = Vec::new();
        let mut current = name;
        for _ in 0..=max_depth.max(1) {
            if seen.contains(&current) {
                return None;
            }
            seen.push(current);
            let style = self.style_def(current)?;
            if !style.is_automatic {
                if current == "Standard" || style.display_name.as_deref() == Some("Standard") {
                    return None;
                }
                return Some(
                    style
                        .display_name
                        .clone()
                        .unwrap_or_else(|| current.replace("_20_", " ")),
                );
            }
            current = style.parent.as_deref()?;
        }
        None
    }

    /// Returns the cached properties of a paragraph style.
    pub(super) fn paragraph_flags(&self, name: &str) -> ParagraphFlags {
        self.paragraph_flags
            .iter()
            .find(|(k, _)| k == name)
            .map(|&(_, flags)| flags)
            .unwrap_or_else(|| ParagraphFlags {
                preformatted: is_preformatted(name),
                blockquote: false,
            })
    }

    fn resolve_paragraph_flags(&self, name: &str, max_depth: usize) -> ParagraphFlags {
        let mut flags = ParagraphFlags::default();
        let mut blockquote = None;
        let mut seen = Vec::new();
        let mut current = name;
        for _ in 0..=max_depth {
            flags.preformatted |= is_preformatted(current);
            if seen.contains(&current) {
                break;
            }
            seen.push(current);
            let Some(style) = self.style_def(current) else {
                break;
            };
            if blockquote.is_none() {
                blockquote = if style.is_list_paragraph {
                    Some(false)
                } else if let Some(mm) = style.margin_left_mm {
                    Some(mm >= BLOCKQUOTE_MARGIN_MM)
                } else {
                    style.margin_left_pct.map(|pct| pct > 0.0)
                };
            }
            let Some(parent) = style.parent.as_deref() else {
                break;
            };
            current = parent;
        }
        flags.blockquote = blockquote.unwrap_or(false);
        flags
    }

    /// Looks up the list level definition for `list_style_name` at 1-based `level`.
    pub(super) fn list_level(&self, list_style_name: &str, level: usize) -> Option<ListLevelKind> {
        let ls = self
            .list_styles
            .iter()
            .find(|(k, _)| k == list_style_name)
            .map(|(_, v)| v)?;
        match ls.levels.binary_search_by_key(&level, |(l, _)| *l) {
            Ok(idx) => Some(ls.levels[idx].1),
            Err(idx) => {
                // Fallback: use the nearest defined level <= level, or level 1.
                if idx > 0 {
                    Some(ls.levels[idx - 1].1)
                } else {
                    ls.levels.first().map(|(_, k)| *k)
                }
            }
        }
    }
}

fn is_preformatted(name: &str) -> bool {
    matches!(name, "Preformatted_20_Text" | "Preformatted_Text")
}

fn parse_style_def(el: &XmlElement) -> StyleDef {
    let mut def = StyleDef {
        parent: el.attr(STYLE, "parent-style-name").map(str::to_owned),
        display_name: el.attr(STYLE, "display-name").map(str::to_owned),
        is_automatic: false,
        is_list_paragraph: el
            .attr(STYLE, "list-style-name")
            .is_some_and(|name| !name.is_empty()),
        text: TextProps::default(),
        latin_language: None,
        margin_left_mm: None,
        margin_left_pct: None,
    };

    for child in el.elements() {
        if is_el(child, STYLE, "text-properties") {
            parse_text_props(child, &mut def.text);
            def.latin_language = parse_latin_language(child);
        } else if is_el(child, STYLE, "paragraph-properties")
            && let Some(ml) = child.attr(FO, "margin-left")
        {
            if let Some(pct) = ml.trim().strip_suffix('%') {
                if let Ok(v) = pct.trim().parse::<f64>()
                    && v.is_finite()
                {
                    def.margin_left_pct = Some(v);
                }
            } else if let Some(mm) = parse_length_mm(ml) {
                def.margin_left_mm = Some(mm);
            }
        }
    }
    def
}

fn parse_latin_language(el: &XmlElement) -> Option<String> {
    if matches!(el.attr(STYLE, "script-type"), Some("asian" | "complex")) {
        return Some(String::new());
    }
    if let Some(tag) = el.attr(STYLE, "rfc-language-tag") {
        return Some(tag.to_owned());
    }
    let script = el.attr(FO, "script");
    let country = el.attr(FO, "country");
    let Some(language) = el.attr(FO, "language") else {
        return (script.is_some() || country.is_some()).then(String::new);
    };
    if language.is_empty() || language == "none" {
        return Some(String::new());
    }
    let mut tag = language.to_ascii_lowercase();
    for part in [script, country].into_iter().flatten() {
        if !part.is_empty() && part != "none" {
            tag.push('-');
            tag.push_str(part);
        }
    }
    Some(tag)
}

fn parse_text_props(el: &XmlElement, props: &mut TextProps) {
    if let Some(weight) = el.attr(FO, "font-weight") {
        let w = weight.trim();
        if w.eq_ignore_ascii_case("bold") {
            props.bold = true;
        } else if let Ok(num) = w.parse::<u32>()
            && num >= 600
        {
            props.bold = true;
        }
    }
    if let Some(style) = el.attr(FO, "font-style") {
        let s = style.trim();
        if s.eq_ignore_ascii_case("italic") || s.eq_ignore_ascii_case("oblique") {
            props.italic = true;
        }
    }
    if let Some(ul) = el.attr(STYLE, "text-underline-style")
        && !ul.trim().eq_ignore_ascii_case("none")
        && !ul.trim().is_empty()
    {
        props.underline = true;
    }
    if let Some(lt) = el.attr(STYLE, "text-line-through-style")
        && !lt.trim().eq_ignore_ascii_case("none")
        && !lt.trim().is_empty()
    {
        props.strikeout = true;
    }
    if let Some(pos) = el.attr(STYLE, "text-position") {
        let first = pos.split_whitespace().next().unwrap_or("");
        if first.eq_ignore_ascii_case("super") {
            props.vertical = Some(VerticalPos::Super);
        } else if first.eq_ignore_ascii_case("sub") {
            props.vertical = Some(VerticalPos::Sub);
        } else if let Some(num_str) = first.strip_suffix('%')
            && let Ok(v) = num_str.parse::<f64>()
            && v.is_finite()
        {
            if v > 0.0 {
                props.vertical = Some(VerticalPos::Super);
            } else if v < 0.0 {
                props.vertical = Some(VerticalPos::Sub);
            } else {
                props.vertical = Some(VerticalPos::Normal);
            }
        }
    }
}

fn parse_list_style(el: &XmlElement) -> ListStyle {
    let mut ls = ListStyle::default();
    for child in el.elements() {
        let Some(level) = child
            .attr(TEXT, "level")
            .and_then(|s| weavon_data::parse_usize(s.trim()))
        else {
            continue;
        };
        if is_el(child, TEXT, "list-level-style-bullet")
            || is_el(child, TEXT, "list-level-style-image")
        {
            ls.set_level(level, ListLevelKind::Bullet);
        } else if is_el(child, TEXT, "list-level-style-number") {
            let start = child
                .attr(TEXT, "start-value")
                .and_then(|s| weavon_data::parse_i64(s.trim()))
                .unwrap_or(1);
            let style = match child.attr(STYLE, "num-format").map(str::trim) {
                Some("1") => ListNumberStyle::Decimal,
                Some("a") => ListNumberStyle::LowerAlpha,
                Some("A") => ListNumberStyle::UpperAlpha,
                Some("i") => ListNumberStyle::LowerRoman,
                Some("I") => ListNumberStyle::UpperRoman,
                _ => ListNumberStyle::DefaultStyle,
            };
            let prefix = child.attr(STYLE, "num-prefix").unwrap_or("");
            let suffix = child.attr(STYLE, "num-suffix").unwrap_or("");
            let delim = match (prefix, suffix) {
                ("", ".") => ListNumberDelim::Period,
                ("", ")") => ListNumberDelim::OneParen,
                ("(", ")") => ListNumberDelim::TwoParens,
                _ => ListNumberDelim::DefaultDelim,
            };
            ls.set_level(
                level,
                ListLevelKind::Number {
                    start,
                    style,
                    delim,
                },
            );
        }
    }
    ls
}

/// Parses an ODF/CSS length string (e.g. `"1cm"`, `"0.5in"`, `"15.9pt"`, `"5.5mm"`)
/// into millimeters.
pub(super) fn parse_length_mm(raw: &str) -> Option<f64> {
    let s = raw.trim();
    let (num_str, factor) = if let Some(n) = s.strip_suffix("mm") {
        (n, 1.0)
    } else if let Some(n) = s.strip_suffix("cm") {
        (n, 10.0)
    } else if let Some(n) = s.strip_suffix("in") {
        (n, 25.4)
    } else if let Some(n) = s.strip_suffix("pt") {
        (n, 25.4 / 72.0)
    } else if let Some(n) = s.strip_suffix("pc") {
        (n, 25.4 / 6.0)
    } else {
        (s.strip_suffix("px")?, 25.4 / 96.0)
    };
    let val = weavon_data::parse_f64(num_str.trim())?;
    if val.is_finite() {
        Some(val * factor)
    } else {
        None
    }
}
