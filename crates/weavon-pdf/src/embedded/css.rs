//! A compact CSS subset for the embedded engine, including CSS Paged Media
//! (`@page`, named pages with the `page` property, `:first` / `:left` /
//! `:right`, `:nth(An+B of <name>)`, margin boxes, `counter(page, style)` /
//! `counter(pages)`, `target-counter()`, `counter-reset: page`, `string-set`),
//! page-break controls, and Flexbox container/item layout rules.

use weavon_ast::SortCold as _;
use weavon_ast::slicing::EditExt as _;

use weavon_ast::Attr;
use weavon_core::shared::{str_from, str_range, str_to};
use weavon_font::{Direction, LineBreakStrictness, WordBreak};

use super::cjk::{
    EmphasisPosition, EmphasisStyle, TextAutospace, TextSpacingTrim, parse_emphasis_position,
    parse_emphasis_style, parse_line_break, parse_word_break,
};
use super::font::Rgb;
use super::hyphen::Hyphens;
use super::layout::Align;
use super::{PageSize, parse_points};

mod box_declarations;
mod box_rule;
mod color;
mod inline_style;
mod page_at_rule;
mod page_rules;
mod selectors;
mod tokens;

#[cfg(test)]
pub(super) use box_declarations::parse_padding_value;
pub(super) use box_declarations::{parse_bool_flag, parse_box_declarations, parse_direction};
use box_declarations::{
    parse_border_value, parse_break_after, parse_break_before, parse_break_inside,
    parse_hanging_punctuation,
};
pub(super) use box_rule::{
    BoxRule, BoxSelector, IndexedBoxRule, LinkPseudoPos, LinkPseudoRule, Rule, VerticalAlign,
};
pub(super) use color::parse_color;
use color::{parse_background_color, parse_background_shorthand};
pub(super) use inline_style::{FamilyName, FontFamily, GenericFamily, inline_style};
use inline_style::{apply_emphasis_shorthand, apply_emphasis_style, line_height, size};
#[cfg(test)]
use page_at_rule::parse_an_plus_b;
pub(super) use page_at_rule::parse_content;
#[cfg(test)]
pub(super) use page_at_rule::parse_page_size;
use page_at_rule::{
    parse_non_neg_pts, parse_page_block, parse_page_name, parse_page_prelude, parse_page_selector,
    parse_string_set,
};
pub(super) use page_rules::{
    ContentItem, CounterStyle, LeaderKind, MarginBoxPos, MarginBoxRule, NthOf, PageGroup, PageRule,
    PageRules, StringPolicy,
};
use selectors::{parse_box_selector, parse_link_pseudo_body, parse_link_pseudo_selector};
pub(super) use tokens::split_tokens;
use tokens::{is_css_ident, parse_css_string, scan_parens, split_top_level_commas, truncate_utf8};

/// A font size: points, or a factor of the body size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Size {
    Points(f64),
    Relative(f64),
}

impl Size {
    pub(super) fn resolve(self, base: f64) -> f64 {
        match self {
            Size::Points(points) => points,
            Size::Relative(factor) => factor * base,
        }
    }
}

/// Page-break behavior before an element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BreakBefore {
    Auto,
    Page,
    Left,
    Right,
}

/// Page-break behavior inside an element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BreakInside {
    Auto,
    Avoid,
}

/// Page-break behavior after an element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BreakAfter {
    Auto,
    Avoid,
    Page,
}

/// CSS `display` mode for block and inline elements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Display {
    Block,
    Flex,
    None,
}

/// CSS `flex-direction`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum FlexDirection {
    #[default]
    Row,
    Column,
}

/// CSS `flex-wrap`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum FlexWrap {
    #[default]
    Nowrap,
    Wrap,
}

/// CSS `justify-content`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum JustifyContent {
    #[default]
    FlexStart,
    Center,
    FlexEnd,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

/// CSS `align-items`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum AlignItems {
    #[default]
    Stretch,
    FlexStart,
    FlexEnd,
    Center,
}

/// CSS `flex-basis` or `width` specification.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum FlexBasis {
    Auto,
    Points(f64),
    Percent(f64),
    Calc { percent: f64, offset_pt: f64 },
}

impl FlexBasis {
    /// Resolves this basis against a container width `container_w`, returning
    /// `None` for `auto`.
    pub(super) fn resolve(self, container_w: f64) -> Option<f64> {
        match self {
            FlexBasis::Auto => None,
            FlexBasis::Points(pt) => Some(pt.max(0.0)),
            FlexBasis::Percent(frac) => Some((container_w * frac).max(0.0)),
            FlexBasis::Calc { percent, offset_pt } => {
                Some((container_w * percent + offset_pt).max(0.0))
            }
        }
    }
}

/// The parsed style sheet.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Sheet {
    pub(super) page_size: Option<PageSize>,
    /// The top margin of the default `@page` rule, in points.
    pub(super) margin: Option<f64>,
    pub(super) page: PageRules,
    pub(super) body: Rule,
    pub(super) para: Rule,
    pub(super) headings: [Rule; 6],
    pub(super) class_rules: Vec<(String, Vec<IndexedBoxRule>)>,
    pub(super) tag_rules: Vec<(String, Vec<IndexedBoxRule>)>,
    pub(super) id_rules: Vec<(String, Vec<IndexedBoxRule>)>,
    pub(super) link_pseudo: Vec<LinkPseudoRule>,
}

impl Sheet {
    /// The distinct family names that the `font-family` declarations of the
    /// sheet name, in first-seen order. A generic family or a CSS-wide
    /// keyword names no installed font file and stays out.
    pub(super) fn font_family_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for family in [&self.body.family, &self.para.family]
            .into_iter()
            .chain(self.headings.iter().map(|rule| &rule.family))
            .chain(
                self.class_rules
                    .iter()
                    .chain(&self.tag_rules)
                    .chain(&self.id_rules)
                    .flat_map(|(_, rules)| rules.iter().map(|rule| &rule.rule.family)),
            )
            .flatten()
        {
            remember_family(family, &mut names, &mut seen);
        }
        for rule in [
            &self.page.default,
            &self.page.first,
            &self.page.left,
            &self.page.right,
        ]
        .into_iter()
        .chain(
            self.page
                .named
                .iter()
                .flat_map(|(_, named)| [&named.base, &named.first, &named.left, &named.right]),
        )
        .chain(self.page.nth.iter().map(|(_, _, rule)| rule))
        {
            for family in rule
                .boxes
                .iter()
                .flatten()
                .filter_map(|mbox| mbox.family.as_ref())
            {
                remember_family(family, &mut names, &mut seen);
            }
        }
        names
    }
}

/// Adds the family names of `family` to `names`, once. `seen` holds the
/// lowercase form of each name that `names` holds.
fn remember_family(
    family: &FontFamily,
    names: &mut Vec<String>,
    seen: &mut std::collections::HashSet<String>,
) {
    for name in family.literals() {
        if seen.insert(name.to_ascii_lowercase()) {
            names.push(name.to_owned());
        }
    }
}

fn find_rules<'a>(
    map: &'a [(String, Vec<IndexedBoxRule>)],
    key: &str,
) -> Option<&'a [IndexedBoxRule]> {
    map.binary_search_by(|(k, _)| k.as_str().cmp(key))
        .ok()
        .map(|i| map[i].1.as_slice())
}

fn rules_bucket<'a>(
    map: &'a mut Vec<(String, Vec<IndexedBoxRule>)>,
    key: &str,
) -> &'a mut Vec<IndexedBoxRule> {
    match map.binary_search_by(|(k, _)| k.as_str().cmp(key)) {
        Ok(i) => &mut map[i].1,
        Err(i) => {
            map.insert_at(i, (key.to_owned(), Vec::new()));
            &mut map[i].1
        }
    }
}

impl Sheet {
    /// Resolves all matching stylesheet [`BoxRule`]s for an element of HTML
    /// tag `tag` with attributes `attr` inside `ancestor_classes`.
    pub(super) fn resolve_box(
        &self,
        tag: &str,
        attr: &Attr,
        ancestor_classes: &[String],
    ) -> BoxRule {
        let mut matched: Vec<&IndexedBoxRule> = Vec::new();
        if let Some(rules) = find_rules(&self.tag_rules, tag) {
            for entry in rules {
                if entry.selector.matches(tag, attr, ancestor_classes) {
                    matched.push(entry);
                }
            }
        }
        for class in &attr.classes {
            if let Some(rules) = find_rules(&self.class_rules, class.as_str()) {
                for entry in rules {
                    if entry.selector.matches(tag, attr, ancestor_classes) {
                        matched.push(entry);
                    }
                }
            }
        }
        if !attr.id.is_empty()
            && let Some(rules) = find_rules(&self.id_rules, attr.id.as_str())
        {
            for entry in rules {
                if entry.selector.matches(tag, attr, ancestor_classes) {
                    matched.push(entry);
                }
            }
        }
        matched.sort_cold_by_key(|entry| (entry.selector.specificity(), entry.order));
        let mut out = BoxRule::default();
        for entry in matched {
            out.merge(&entry.rule);
        }
        out
    }

    /// Returns `true` when any CSS rule uses `target-counter(...)`.
    pub(super) fn has_target_counters(&self) -> bool {
        self.link_pseudo
            .iter()
            .any(LinkPseudoRule::uses_target_counter)
    }

    fn insert_box_rule(&mut self, selector: BoxSelector, order: usize, rule: BoxRule) {
        let bucket = if let Some(class) = &selector.class {
            rules_bucket(&mut self.class_rules, class)
        } else if let Some(id) = &selector.id {
            rules_bucket(&mut self.id_rules, id)
        } else if let Some(tag) = &selector.tag {
            rules_bucket(&mut self.tag_rules, tag)
        } else {
            return;
        };
        if let Some(existing) = bucket.iter_mut().find(|e| e.selector == selector) {
            existing.rule.merge(&rule);
            existing.order = order;
        } else {
            bucket.push(IndexedBoxRule {
                selector,
                order,
                rule,
            });
        }
    }
}

/// The largest style sheet that the engine reads, in bytes. The rest of a
/// longer style sheet does not count.
const MAX_CSS_BYTES: usize = 1 << 20;
/// The largest number of top-level rules that the engine reads.
const MAX_RULES: usize = 8192;
/// The largest number of selectors that the engine reads in all rules.
const MAX_SELECTORS: usize = 16_384;
/// The largest number of declarations that the engine reads in one rule.
const MAX_DECLARATIONS: usize = 256;
/// The largest number of stored class/tag/id box rules.
const MAX_BOX_RULES: usize = 2048;
/// The largest number of stored link pseudo-element rules.
const MAX_LINK_PSEUDO_RULES: usize = 256;
/// The largest number of items in one CSS `content:` list.
const MAX_CONTENT_ITEMS: usize = 32;
/// The largest total UTF-8 byte length of literal text in one CSS `content:` list.
const MAX_CONTENT_TEXT_BYTES: usize = 512;
/// The largest byte length of a CSS `string()` / `string-set` identifier.
const MAX_STRING_NAME_BYTES: usize = 64;
/// Maximum allowed magnitude for `flex-grow` and `flex-shrink`.
const MAX_FLEX_FACTOR: f64 = 1.0e6;

/// The `@page` selector of one rule in a selector list.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PageTarget {
    /// `@page`, optionally with a page name (`@page cover`).
    Named(Option<String>),
    /// `@page :first`, `@page cover:first`, or the named variants.
    Pseudo(Option<String>, PagePseudo),
}

/// The pseudo-class of an `@page` selector.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PagePseudo {
    First,
    Left,
    Right,
    /// `:nth(An+B of <name>)`. The page groups syntax requires the name.
    Nth(NthOf, String),
}

/// Parsed target for a link pseudo-element selector.
struct LinkPseudoTarget {
    pos: LinkPseudoPos,
    ancestor_class: Option<String>,
    ancestor_id: Option<String>,
    link_class: Option<String>,
    internal_only: bool,
}

/// The rules of the sheet that one selector list sets.
#[derive(Default)]
struct Targets {
    pages: Vec<PageTarget>,
    body: bool,
    para: bool,
    headings: [bool; 6],
    box_selectors: Vec<BoxSelector>,
    link_pseudos: Vec<LinkPseudoTarget>,
}

impl Targets {
    fn any(&self) -> bool {
        !self.pages.is_empty()
            || self.body
            || self.para
            || self.headings.contains(&true)
            || !self.box_selectors.is_empty()
            || !self.link_pseudos.is_empty()
    }

    fn add(&mut self, selector: &str) {
        let selector = selector.trim();
        if selector.is_empty() {
            return;
        }
        if let Some(page) = parse_page_selector(selector) {
            if !self.pages.contains(&page) {
                self.pages.push(page);
            }
            return;
        }
        if let Some(lp) = parse_link_pseudo_selector(selector) {
            self.link_pseudos.push(lp);
            return;
        }
        if ["body", "html", ":root"]
            .iter()
            .any(|name| selector.eq_ignore_ascii_case(name))
        {
            self.body = true;
            return;
        }
        if selector.eq_ignore_ascii_case("p") {
            self.para = true;
            return;
        }
        if let [b'h' | b'H', digit @ b'1'..=b'6'] = selector.as_bytes()
            && let Some(slot) = self.headings.get_mut(usize::from(digit - b'1'))
        {
            *slot = true;
            return;
        }
        if let Some(bs) = parse_box_selector(selector)
            && !self.box_selectors.contains(&bs)
        {
            self.box_selectors.push(bs);
        }
    }
}

/// Parses a style sheet. Unknown rules and declarations do not count.
///
/// The work is linear in the size of the style sheet: each declaration
/// block is parsed once, and only when a selector of the rule is one that
/// the engine uses. [`MAX_CSS_BYTES`], [`MAX_RULES`], [`MAX_SELECTORS`],
/// [`MAX_DECLARATIONS`], [`MAX_BOX_RULES`] and [`MAX_LINK_PSEUDO_RULES`]
/// bound the input.
pub(super) fn parse_sheet(css: &str) -> Sheet {
    let mut sheet = Sheet::default();
    let mut cut = css.len().min(MAX_CSS_BYTES);
    while !css.is_char_boundary(cut) {
        cut -= 1;
    }
    let css = strip_comments(str_to(css, cut));
    let mut selector_budget = MAX_SELECTORS;
    let mut box_rule_count = 0usize;
    let mut order = 0usize;
    let mut rest = css.as_str();
    let mut rule_count = 0usize;

    while rule_count < MAX_RULES {
        let Some((selectors, body, after)) = next_block(rest) else {
            break;
        };
        rest = after;
        rule_count += 1;

        let mut targets = Targets::default();
        if !parse_page_prelude(selectors, &mut selector_budget, &mut targets) {
            for selector in selectors.split(',') {
                if selector_budget == 0 {
                    break;
                }
                selector_budget -= 1;
                targets.add(selector);
            }
        }
        if !targets.any() {
            if selector_budget == 0 {
                break;
            }
            continue;
        }

        if !targets.pages.is_empty() {
            let mut parsed = PageRule::default();
            parse_page_block(body, &mut parsed);
            for target in &targets.pages {
                match target {
                    PageTarget::Named(None) => sheet.page.default.merge(&parsed),
                    PageTarget::Named(Some(name)) => {
                        sheet.page.named_rule_mut(name).base.merge(&parsed);
                    }
                    PageTarget::Pseudo(name, pseudo) => {
                        let named = name.as_deref().map(|n| sheet.page.named_rule_mut(n));
                        match (named, pseudo) {
                            (None, PagePseudo::First) => sheet.page.first.merge(&parsed),
                            (None, PagePseudo::Left) => sheet.page.left.merge(&parsed),
                            (None, PagePseudo::Right) => sheet.page.right.merge(&parsed),
                            (None, PagePseudo::Nth(nth, of_name)) => {
                                sheet
                                    .page
                                    .nth
                                    .push((*nth, Some(of_name.clone()), parsed.clone()));
                            }
                            (Some(rules), PagePseudo::First) => rules.first.merge(&parsed),
                            (Some(rules), PagePseudo::Left) => rules.left.merge(&parsed),
                            (Some(rules), PagePseudo::Right) => rules.right.merge(&parsed),
                            (Some(rules), PagePseudo::Nth(nth, _)) => {
                                rules.nth.push((*nth, parsed.clone()));
                            }
                        }
                    }
                }
            }
        }

        let need_decls = targets.body
            || targets.para
            || targets.headings.contains(&true)
            || !targets.box_selectors.is_empty()
            || !targets.link_pseudos.is_empty();
        if need_decls {
            let decls = declarations(body);
            if targets.body {
                apply(&mut sheet.body, &decls);
            }
            if targets.para {
                apply(&mut sheet.para, &decls);
            }
            for (rule, set) in sheet.headings.iter_mut().zip(targets.headings) {
                if set {
                    apply(rule, &decls);
                }
            }
            if !targets.box_selectors.is_empty() && box_rule_count < MAX_BOX_RULES {
                let mut box_rule = BoxRule::default();
                parse_box_declarations(&decls, &mut box_rule);
                if !box_rule.is_empty() {
                    for selector in targets.box_selectors {
                        if box_rule_count >= MAX_BOX_RULES {
                            break;
                        }
                        order += 1;
                        box_rule_count += 1;
                        sheet.insert_box_rule(selector, order, box_rule.clone());
                    }
                }
            }
            if !targets.link_pseudos.is_empty()
                && sheet.link_pseudo.len() < MAX_LINK_PSEUDO_RULES
                && let Some(lp_style) = parse_link_pseudo_body(&decls)
            {
                for target in targets.link_pseudos {
                    if sheet.link_pseudo.len() >= MAX_LINK_PSEUDO_RULES {
                        break;
                    }
                    sheet.link_pseudo.push(LinkPseudoRule {
                        pos: target.pos,
                        ancestor_class: target.ancestor_class,
                        ancestor_id: target.ancestor_id,
                        link_class: target.link_class,
                        internal_only: target.internal_only,
                        leader: match lp_style.content.first() {
                            Some(ContentItem::Leader(kind)) => Some(*kind),
                            _ => None,
                        },
                        content: lp_style.content.clone(),
                        color: lp_style.color,
                        bold: lp_style.bold,
                        italic: lp_style.italic,
                        font_size: lp_style.font_size,
                    });
                }
            }
        }

        if selector_budget == 0 {
            break;
        }
    }

    sheet.page_size = sheet.page.default.size;
    sheet.margin = sheet.page.default.margin_top;
    sheet
}

/// Strips `/* ... */` comments while preserving string literals (`"..."` and `'...'`).
fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let bytes = css.as_bytes();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let Some(&b) = bytes.get(i) else {
            break;
        };
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                out.push('\\');
                i += 1;
                let ch = str_from(css, i).chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8();
                continue;
            }
            let ch = str_from(css, i).chars().next().unwrap_or('\0');
            out.push(ch);
            if b == q {
                quote = None;
            }
            i += ch.len_utf8();
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            out.push(b as char);
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && bytes.get(i..i + 2) != Some(b"*/") {
                i += 1;
            }
            if i + 1 < bytes.len() {
                i += 2;
            } else {
                break;
            }
            continue;
        }
        let ch = str_from(css, i).chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Scans the next top-level `prelude { body }` block, handling nested `{ ... }`
/// blocks and quoted strings.
fn next_block(css: &str) -> Option<(&str, &str, &str)> {
    let bytes = css.as_bytes();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    let mut open = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'{' => {
                open = Some(i);
                i += 1;
                break;
            }
            _ => {}
        }
        i += 1;
    }
    let open = open?;
    let mut depth = 1usize;
    let mut close = bytes.len();
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    close = i;
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    let prelude = str_to(css, open);
    let body = str_range(css, open + 1, close);
    let after = if close < bytes.len() {
        str_from(css, close + 1)
    } else {
        ""
    };
    Some((prelude, body, after))
}

/// Splits a declaration block on `;` while keeping strings and parenthesized
/// expressions intact.
pub(super) fn declarations(body: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() && out.len() < MAX_DECLARATIONS {
        let start = i;
        let mut quote: Option<u8> = None;
        let mut parens = 0usize;
        while i < bytes.len() {
            let b = bytes[i];
            if let Some(q) = quote {
                if b == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
                i += 1;
                continue;
            }
            match b {
                b'"' | b'\'' => quote = Some(b),
                b'(' => parens += 1,
                b')' => parens = parens.saturating_sub(1),
                b';' if parens == 0 => break,
                _ => {}
            }
            i += 1;
        }
        let decl = str_range(body, start, i);
        if let Some((name, value)) = decl.split_once(':') {
            let value = value.trim().trim_end_matches("!important").trim();
            out.push((name.trim().to_ascii_lowercase(), value.to_owned()));
        }
        if i < bytes.len() && bytes[i] == b';' {
            i += 1;
        }
    }
    out
}

fn apply(rule: &mut Rule, decls: &[(String, String)]) {
    for (name, value) in decls {
        weavon_ast::match_name! { name.as_str(),
            "font-size" => rule.font_size = size(value).or(rule.font_size),
            "line-height" => {
                rule.line_height = line_height(value).or(rule.line_height);
            },
            "margin" => {
                let parts: Vec<&str> = value.split_whitespace().collect();
                let top = parts.first().copied().and_then(size);
                let bottom = match parts.len() {
                    3 | 4 => parts.get(2).copied().and_then(size),
                    _ => top,
                };
                rule.margin_top = top.or(rule.margin_top);
                rule.margin_bottom = bottom.or(rule.margin_bottom);
            },
            "margin-top" => rule.margin_top = size(value).or(rule.margin_top),
            "margin-bottom" => rule.margin_bottom = size(value).or(rule.margin_bottom),
            "color" => rule.color = parse_color(value).or(rule.color),
            "font-family" => rule.family = FontFamily::parse(value).or(rule.family.take()),
            "columns" | "column-count" => {
                rule.columns = value
                    .split_whitespace()
                    .find_map(|part| part.parse::<usize>().ok())
                    .map(|count| count.clamp(1, 2))
                    .or(rule.columns);
            },
            "text-align" => {
                rule.text_align = Align::parse(value).or(rule.text_align);
            },
            "direction" => {
                rule.direction = parse_direction(value).or(rule.direction);
            },
            "hyphens" | "-webkit-hyphens" => {
                rule.hyphens = Hyphens::parse(value).or(rule.hyphens);
            },
            "hanging-punctuation" => {
                rule.protrusion = parse_hanging_punctuation(value).or(rule.protrusion);
            },
            "text-autospace" => {
                rule.text_autospace = TextAutospace::parse(value).or(rule.text_autospace);
            },
            "text-spacing-trim" => {
                rule.text_spacing_trim = TextSpacingTrim::parse(value).or(rule.text_spacing_trim);
            },
            "line-break" => {
                rule.line_break = parse_line_break(value).or(rule.line_break);
            },
            "word-break" => {
                rule.word_break = parse_word_break(value).or(rule.word_break);
            },
            "text-indent" => {
                rule.text_indent = size(value).or(rule.text_indent);
            },
            "text-emphasis" | "-webkit-text-emphasis" => {
                apply_emphasis_shorthand(&mut rule.text_emphasis, value);
            },
            "text-emphasis-style" | "-webkit-text-emphasis-style" => {
                apply_emphasis_style(&mut rule.text_emphasis, value);
            },
            "text-emphasis-color" | "-webkit-text-emphasis-color" => {
                if let Some(col) = parse_color(value)
                    && let Some(Some(em)) = rule.text_emphasis.as_mut()
                {
                    em.color = Some(col);
                }
            },
            "text-emphasis-position" | "-webkit-text-emphasis-position" => {
                if let Some(pos) = parse_emphasis_position(value)
                    && let Some(Some(em)) = rule.text_emphasis.as_mut()
                {
                    em.position = pos;
                }
            },
            "microtype" | "-weavon-microtype" => {
                if let Some(enabled) = parse_bool_flag(value) {
                    rule.protrusion = Some(enabled);
                    rule.expansion = Some(enabled);
                }
            },
            "break-before" | "page-break-before" => {
                rule.break_before = parse_break_before(value).or(rule.break_before);
            },
            "break-inside" | "page-break-inside" => {
                rule.break_inside = parse_break_inside(value).or(rule.break_inside);
            },
            "break-after" | "page-break-after" => {
                rule.break_after = parse_break_after(value).or(rule.break_after);
            },
            "string-set" => {
                rule.string_set = parse_string_set(value).or_else(|| rule.string_set.clone());
            },
            "page" => rule.page = parse_page_name(value).or_else(|| rule.page.clone()),
            "display" => weavon_ast::match_name! { value.to_ascii_lowercase().as_str(),
                "none" => rule.display = Some(Display::None),
                "flex" | "inline-flex" => rule.display = Some(Display::Flex),
                "block" | "inline" | "inline-block" => rule.display = Some(Display::Block),
                _ => {}
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page group of a page in a document without named pages.
    fn unnamed() -> PageGroup<'static> {
        PageGroup {
            name: None,
            position: 1,
        }
    }

    #[test]
    fn parses_vertical_align_units() {
        let shift = |value: &str| VerticalAlign::parse(value).map(|align| align.shift(10.0, 14.0));
        assert_eq!(shift("baseline"), Some(0.0));
        assert_eq!(shift("middle"), Some(0.0));
        assert_eq!(shift("-6pt"), Some(-6.0));
        assert_eq!(shift("-0.2em"), Some(-2.0));
        assert_eq!(shift("1.5em"), Some(15.0));
        assert_eq!(shift("2ex"), Some(10.0));
        assert_eq!(shift("50%"), Some(7.0));
        assert_eq!(shift("-25%"), Some(-3.5));
        assert_eq!(shift("2vw"), None);
        assert_eq!(shift("em"), None);
    }

    #[test]
    fn parses_the_page_body_and_heading_rules() {
        let sheet = parse_sheet(
            "/* x */ @page { size: A4; margin: 2cm 1cm } body { font-size: 12pt; line-height: 1.5; columns: 2; color: #333 }\nh1, h2 { font-size: 2em; color: rgb(255, 0, 0); margin: 10pt 0 4pt }",
        );
        assert_eq!(sheet.page_size, Some(PageSize::A4));
        assert!((sheet.margin.unwrap_or(0.0) - 56.69).abs() < 0.01);
        assert!((sheet.page.default.margin_left.unwrap_or(0.0) - 28.35).abs() < 0.01);
        assert_eq!(sheet.body.font_size, Some(Size::Points(12.0)));
        assert_eq!(sheet.body.line_height, Some(1.5));
        assert_eq!(sheet.body.columns, Some(2));
        assert_eq!(sheet.headings[1].font_size, Some(Size::Relative(2.0)));
        assert_eq!(sheet.headings[0].color, Some([1.0, 0.0, 0.0]));
        assert_eq!(sheet.headings[0].margin_bottom, Some(Size::Points(4.0)));
    }

    #[test]
    fn parses_page_pseudo_classes_and_margin_boxes() {
        let css = r#"
            @page {
                size: A4;
                margin: 72pt 54pt;
                @top-left { content: "Handbook"; font-size: 9pt; color: #555; border-bottom: 0.5pt solid #ccc; }
                @bottom-center { content: "Page " counter(page) " of " counter(pages); font-style: italic; }
            }
            @page :first {
                margin-top: 108pt;
                @top-left { content: none; }
                @bottom-center { content: ""; }
            }
            @page :left {
                margin: 72pt 54pt 72pt 90pt;
                @top-left { content: counter(page); }
                @top-right { content: string(chapter, first); }
            }
            @page :right {
                margin: 72pt 90pt 72pt 54pt;
                @top-left { content: string(chapter); }
                @top-right { content: counter(page); font-weight: bold; }
            }
        "#;
        let sheet = parse_sheet(css);
        // Page 0 (1st page, odd -> :right then :first overrides)
        let p0 = sheet.page.resolve(0, unnamed());
        assert_eq!(p0.margin_top, Some(108.0));
        assert_eq!(p0.margin_left, Some(54.0));
        assert_eq!(p0.margin_right, Some(90.0));
        assert_eq!(
            p0.boxes[MarginBoxPos::TopLeft.index()]
                .as_ref()
                .and_then(|b| b.content.clone()),
            Some(None)
        );
        assert_eq!(
            p0.boxes[MarginBoxPos::BottomCenter.index()]
                .as_ref()
                .and_then(|b| b.content.clone()),
            Some(Some(vec![]))
        );

        // Page 1 (2nd page, even -> :left)
        let p1 = sheet.page.resolve(1, unnamed());
        assert_eq!(p1.margin_left, Some(90.0));
        assert_eq!(p1.margin_right, Some(54.0));
        assert_eq!(
            p1.boxes[MarginBoxPos::TopLeft.index()]
                .as_ref()
                .and_then(|b| b.content.clone()),
            Some(Some(vec![ContentItem::CounterPage(CounterStyle::Decimal)]))
        );
        assert_eq!(
            p1.boxes[MarginBoxPos::TopRight.index()]
                .as_ref()
                .and_then(|b| b.content.clone()),
            Some(Some(vec![ContentItem::StringRef(
                "chapter".into(),
                StringPolicy::First
            )]))
        );
        assert_eq!(
            p1.boxes[MarginBoxPos::BottomCenter.index()]
                .as_ref()
                .and_then(|b| b.content.clone()),
            Some(Some(vec![
                ContentItem::Text("Page ".into()),
                ContentItem::CounterPage(CounterStyle::Decimal),
                ContentItem::Text(" of ".into()),
                ContentItem::CounterPages,
            ]))
        );

        // Page 2 (3rd page, odd -> :right)
        let p2 = sheet.page.resolve(2, unnamed());
        assert_eq!(p2.margin_left, Some(54.0));
        assert_eq!(p2.margin_right, Some(90.0));
        assert_eq!(
            p2.boxes[MarginBoxPos::TopRight.index()]
                .as_ref()
                .and_then(|b| b.bold),
            Some(true)
        );
    }

    #[test]
    fn parses_target_counter_break_and_flex_rules() {
        let css = r##"
            .toc a::after, a.toc-link::after {
                content: " ... " target-counter(attr(href url), page);
                color: #444;
            }
            a[href^="#"]::after {
                content: " (p. " target-counter(attr(href), page) ")";
            }
            .grid {
                display: flex;
                flex-direction: row;
                flex-wrap: wrap;
                gap: 10pt 12pt;
                justify-content: space-between;
                align-items: stretch;
            }
            .card {
                flex: 0 0 calc(50% - 6pt);
                padding: 8pt 10pt;
                border: 1pt solid #999;
                border-radius: 4pt;
                background: #f5f5f5;
                break-inside: avoid;
            }
            h1 {
                break-before: page;
                break-after: avoid;
                string-set: chapter content(text);
            }
        "##;
        let sheet = parse_sheet(css);
        assert!(sheet.has_target_counters());
        assert_eq!(sheet.link_pseudo.len(), 3);
        assert_eq!(sheet.headings[0].break_before, Some(BreakBefore::Page));
        assert_eq!(sheet.headings[0].break_after, Some(BreakAfter::Avoid));
        assert_eq!(sheet.headings[0].string_set.as_deref(), Some("chapter"));

        let grid_attr = Attr::new("", vec!["grid".into()], vec![]);
        let grid = sheet.resolve_box("div", &grid_attr, &[]);
        assert_eq!(grid.display, Some(Display::Flex));
        assert_eq!(grid.flex_direction, Some(FlexDirection::Row));
        assert_eq!(grid.flex_wrap, Some(FlexWrap::Wrap));
        assert_eq!(grid.row_gap, Some(10.0));
        assert_eq!(grid.column_gap, Some(12.0));
        assert_eq!(grid.justify_content, Some(JustifyContent::SpaceBetween));
        assert_eq!(grid.align_items, Some(AlignItems::Stretch));

        let card_attr = Attr::new("", vec!["card".into()], vec![]);
        let card = sheet.resolve_box("div", &card_attr, &["grid".into()]);
        assert_eq!(card.flex_grow, Some(0.0));
        assert_eq!(card.flex_shrink, Some(0.0));
        assert_eq!(
            card.flex_basis,
            Some(FlexBasis::Calc {
                percent: 0.5,
                offset_pt: -6.0
            })
        );
        assert_eq!(card.border_radius, Some(4.0));
        assert_eq!(card.break_inside, Some(BreakInside::Avoid));
    }

    #[test]
    fn parses_page_size_landscape_and_two_lengths() {
        assert_eq!(
            parse_page_size("A4 landscape"),
            Some(PageSize::Custom {
                width_pt: 841.89,
                height_pt: 595.28,
            })
        );
        assert_eq!(
            parse_page_size("6in 9in"),
            Some(PageSize::Custom {
                width_pt: 432.0,
                height_pt: 648.0,
            })
        );
    }

    #[test]
    fn hostile_selector_lists_stay_linear() {
        // 100 000 selectors on one long declaration block.
        let selectors = vec!["p.x"; 100_000].join(",");
        let body = "color: red;".repeat(20_000);
        let css = format!("{selectors}, h2 {{ {body} font-size: 3em }} h3 {{ color: blue }}");
        let started = std::time::Instant::now();
        let sheet = parse_sheet(&css);
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(started.elapsed() < std::time::Duration::from_secs(2));
        }
        // The selector budget ends the sheet before `h2`.
        assert_eq!(sheet.headings[1], Rule::default());
        assert_eq!(sheet.headings[2], Rule::default());

        // Many unknown rules with large blocks are skipped without parsing.
        let rule = format!("div {{ {} }}", "margin: 1pt;".repeat(100));
        let css = format!("{}h1, H1, h1 {{ font-size: 20pt }}", rule.repeat(800));
        let sheet = parse_sheet(&css);
        assert_eq!(sheet.headings[0].font_size, Some(Size::Points(20.0)));
        assert_eq!(sheet.body, Rule::default());
    }

    #[test]
    fn the_style_sheet_size_is_bounded() {
        let mut css = " ".repeat(MAX_CSS_BYTES - 4);
        css.push_str("é body { color: red }");
        assert_eq!(parse_sheet(&css).body.color, None);
        let rules = "x { color: red } ".repeat(MAX_RULES);
        let sheet = parse_sheet(&format!("{rules}body {{ color: red }}"));
        assert_eq!(sheet.body.color, None);
        let declarations = "color: red;".repeat(MAX_DECLARATIONS);
        let sheet = parse_sheet(&format!("body {{ {declarations} line-height: 2 }}"));
        assert_eq!(sheet.body.line_height, None);
        assert_eq!(sheet.body.color, Some([1.0, 0.0, 0.0]));
    }

    #[test]
    fn parses_inline_styles_and_colors() {
        let style = inline_style(
            "color: navy; background-color: #ff0; font-weight: 700; font-style: italic; text-decoration: underline line-through",
        );
        assert_eq!(style.color, Some([0.0, 0.0, 128.0 / 255.0]));
        assert_eq!(style.background, Some([1.0, 1.0, 0.0]));
        assert_eq!(style.bold, Some(true));
        assert_eq!(style.italic, Some(true));
        assert!(style.underline && style.strike);
        assert_eq!(parse_color("nonsense"), None);
    }

    #[test]
    fn parses_typography_rules_for_body_paragraphs_and_headings() {
        let sheet = parse_sheet(
            "body { text-align: justify; hyphens: auto; microtype: on } \
             p { hyphens: manual; hanging-punctuation: none } \
             h1 { text-align: center }",
        );
        assert_eq!(sheet.body.text_align, Some(Align::Justify));
        assert_eq!(sheet.body.hyphens, Some(Hyphens::Auto));
        assert_eq!(sheet.body.protrusion, Some(true));
        assert_eq!(sheet.body.expansion, Some(true));
        assert_eq!(sheet.para.hyphens, Some(Hyphens::Manual));
        assert_eq!(sheet.para.protrusion, Some(false));
        assert_eq!(sheet.headings[0].text_align, Some(Align::Center));
    }

    #[test]
    fn parses_named_page_rules_and_the_page_property() {
        let css = r#"
            @page { @bottom-center { content: counter(page); } }
            @page cover { @bottom-center { content: none; } }
            @page toc { margin-top: 90pt; @bottom-center { content: counter(page, upper-roman); } }
            @page body:first { counter-reset: page 1; }
            @page :nth(1 of toc) { counter-reset: page 1; }
            .cover { page: cover; }
            .toc { page: toc; }
        "#;
        let sheet = parse_sheet(css);
        // `@page body:first` names a group that has no `@page body` rule.
        assert_eq!(sheet.page.named.len(), 3);

        let toc = PageGroup {
            name: Some("toc"),
            position: 1,
        };
        let rule = sheet.page.resolve(1, toc);
        assert_eq!(rule.margin_top, Some(90.0));
        assert_eq!(rule.page_counter_start, Some(1));
        assert_eq!(
            rule.boxes[MarginBoxPos::BottomCenter.index()]
                .as_ref()
                .and_then(|b| b.content.clone()),
            Some(Some(vec![ContentItem::CounterPage(
                CounterStyle::UpperRoman
            )]))
        );
        assert_eq!(sheet.page.page_dims(1, toc).margin_top, Some(90.0));

        let cover = PageGroup {
            name: Some("cover"),
            position: 1,
        };
        let rule = sheet.page.resolve(0, cover);
        assert_eq!(
            rule.boxes[MarginBoxPos::BottomCenter.index()]
                .as_ref()
                .and_then(|b| b.content.clone()),
            Some(None)
        );
        // The default rule still applies where the named rule says nothing.
        assert_eq!(sheet.page.resolve(0, cover).margin_top, None);

        let body = PageGroup {
            name: Some("body"),
            position: 1,
        };
        assert_eq!(sheet.page.resolve(2, body).page_counter_start, Some(1));
        let body_later = PageGroup {
            name: Some("body"),
            position: 2,
        };
        assert_eq!(sheet.page.resolve(3, body_later).page_counter_start, None);

        let cover_attr = Attr::new("", vec!["cover".into()], vec![]);
        assert_eq!(
            sheet.resolve_box("div", &cover_attr, &[]).page,
            Some(Some("cover".into()))
        );
        let toc_attr = Attr::new("", vec!["toc".into()], vec![]);
        assert_eq!(
            sheet.resolve_box("div", &toc_attr, &[]).page,
            Some(Some("toc".into()))
        );
        let auto = Attr::new("", vec![], vec![("style".into(), "page: auto".into())]);
        let mut rule = BoxRule::default();
        parse_box_declarations(&declarations("page: auto"), &mut rule);
        assert_eq!(rule.page, Some(None));
        assert_eq!(sheet.resolve_box("div", &auto, &[]).page, None);
    }

    #[test]
    fn parses_page_group_selectors() {
        assert_eq!(
            parse_page_selector("@page :nth(1 of toc)"),
            Some(PageTarget::Pseudo(
                None,
                PagePseudo::Nth(NthOf { a: 0, b: 1 }, "toc".into())
            ))
        );
        assert_eq!(
            parse_page_selector("@page toc:nth(2n+1 of toc)"),
            Some(PageTarget::Pseudo(
                Some("toc".into()),
                PagePseudo::Nth(NthOf { a: 2, b: 1 }, "toc".into())
            ))
        );
        assert_eq!(
            parse_page_selector("@page cover:first"),
            Some(PageTarget::Pseudo(Some("cover".into()), PagePseudo::First))
        );
        assert_eq!(
            parse_page_selector("@page body"),
            Some(PageTarget::Named(Some("body".into())))
        );
        assert_eq!(
            parse_page_selector("@page :left"),
            Some(PageTarget::Pseudo(None, PagePseudo::Left))
        );
        assert_eq!(parse_page_selector("@page :nth(1)"), None);
        assert_eq!(parse_page_selector("@page :nth(1 of)"), None);
        assert_eq!(parse_page_selector("@page :nth(x of toc)"), None);

        assert_eq!(parse_an_plus_b("odd"), Some((2, 1)));
        assert_eq!(parse_an_plus_b("even"), Some((2, 0)));
        assert_eq!(parse_an_plus_b(" 2n + 1 "), Some((2, 1)));
        assert_eq!(parse_an_plus_b("-n+3"), Some((-1, 3)));
        assert_eq!(parse_an_plus_b("n"), Some((1, 0)));
        assert_eq!(parse_an_plus_b("3n"), Some((3, 0)));
        assert_eq!(parse_an_plus_b("4"), Some((0, 4)));
        assert_eq!(parse_an_plus_b("4n-"), None);

        assert!(NthOf { a: 0, b: 1 }.matches(1));
        assert!(!NthOf { a: 0, b: 1 }.matches(2));
        assert!(NthOf { a: 2, b: 1 }.matches(3));
        assert!(!NthOf { a: 2, b: 1 }.matches(4));
        assert!(NthOf { a: -1, b: 3 }.matches(2));
        for (a, b) in [
            (-1, i64::MIN),
            (1, i64::MIN),
            (i64::MIN, i64::MIN),
            (-1, i64::MAX),
        ] {
            let _ = NthOf { a, b }.matches(1);
        }
        assert!(NthOf { a: 1, b: i64::MIN }.matches(1));
        assert!(!NthOf { a: -1, b: i64::MIN }.matches(1));
        assert!(!NthOf { a: -1, b: 3 }.matches(4));
    }

    #[test]
    fn formats_counter_styles() {
        assert_eq!(CounterStyle::Decimal.format(4), "4");
        assert_eq!(CounterStyle::UpperRoman.format(4), "IV");
        assert_eq!(CounterStyle::LowerRoman.format(1994), "mcmxciv");
        assert_eq!(CounterStyle::UpperAlpha.format(1), "A");
        assert_eq!(CounterStyle::LowerAlpha.format(26), "z");
        assert_eq!(CounterStyle::LowerAlpha.format(27), "aa");
        assert_eq!(CounterStyle::UpperRoman.format(0), "0");
        assert_eq!(CounterStyle::UpperRoman.format(4000), "4000");

        assert_eq!(
            parse_content("counter(page, upper-roman)"),
            Some(Some(vec![ContentItem::CounterPage(
                CounterStyle::UpperRoman
            )]))
        );
        assert_eq!(
            parse_content("counter(page, lower-alpha)"),
            Some(Some(vec![ContentItem::CounterPage(
                CounterStyle::LowerAlpha
            )]))
        );
        // An unknown style falls back to decimal.
        assert_eq!(
            parse_content("counter(page, cjk-ideographic)"),
            Some(Some(vec![ContentItem::CounterPage(CounterStyle::Decimal)]))
        );
        assert_eq!(
            parse_content("counter(pages, upper-roman)"),
            Some(Some(vec![ContentItem::CounterPages]))
        );
        assert_eq!(
            parse_content("counter(group-pages)"),
            Some(Some(vec![ContentItem::CounterGroupPages]))
        );
        assert_eq!(
            parse_content("target-counter(attr(href), page, upper-roman)"),
            Some(Some(vec![ContentItem::TargetCounterPage(
                CounterStyle::UpperRoman
            )]))
        );
        assert_eq!(
            parse_content("target-counter(attr(href), page, bogus-style)"),
            Some(Some(vec![ContentItem::TargetCounterPage(
                CounterStyle::Decimal
            )]))
        );
        assert_eq!(
            parse_content("target-counter(attr(href), page, bo gus)"),
            None
        );
    }

    #[test]
    fn unicode_selector_never_panics_on_page_prefix_check() {
        let sheet = parse_sheet(".abcé { color: red } @page { margin: 36pt }");
        assert_eq!(sheet.page.default.margin_top, Some(36.0));
        // Also test multi-byte characters right around byte index 5.
        let _ = parse_sheet("aé { color: blue } .abcé, #xyzé, @pägé { margin: 10pt }");
        assert_eq!(parse_page_selector(".abcé"), None);
    }

    #[test]
    fn parses_comma_separated_page_pseudo_class_lists() {
        let sheet = parse_sheet(
            "@page :left, :right { margin-top: 80pt; @top-center { content: \"Running\"; } } \
             @page :first { margin-top: 120pt; }",
        );
        assert_eq!(sheet.page.page_dims(0, unnamed()).margin_top, Some(120.0));
        assert_eq!(sheet.page.page_dims(1, unnamed()).margin_top, Some(80.0));
        assert_eq!(sheet.page.page_dims(2, unnamed()).margin_top, Some(80.0));
        assert_eq!(
            sheet.page.page_dims(0, unnamed()).size,
            sheet.page.resolve(0, unnamed()).size
        );
        assert_eq!(
            sheet.page.resolve(1, unnamed()).boxes[MarginBoxPos::TopCenter.index()]
                .as_ref()
                .and_then(|b| b.content.clone()),
            Some(Some(vec![ContentItem::Text("Running".into())]))
        );
        assert_eq!(
            sheet.page.resolve(2, unnamed()).boxes[MarginBoxPos::TopCenter.index()]
                .as_ref()
                .and_then(|b| b.content.clone()),
            Some(Some(vec![ContentItem::Text("Running".into())]))
        );
    }

    #[test]
    fn parses_target_counter_strictly() {
        assert_eq!(
            parse_content("target-counter(attr(href), page)"),
            Some(Some(vec![ContentItem::TargetCounterPage(
                CounterStyle::Decimal
            )]))
        );
        assert_eq!(
            parse_content("target-counter(attr(href url), page)"),
            Some(Some(vec![ContentItem::TargetCounterPage(
                CounterStyle::Decimal
            )]))
        );
        assert_eq!(
            parse_content("target-counter( attr( href  url ) , PAGE , decimal )"),
            Some(Some(vec![ContentItem::TargetCounterPage(
                CounterStyle::Decimal
            )]))
        );
        // Reject substring false positives and unsupported counters/attributes.
        assert_eq!(parse_content("target-counter(attr(data-href), page)"), None);
        assert_eq!(parse_content("target-counter(attr(href), pages)"), None);
        assert_eq!(parse_content("target-counter(attr(href), mypage)"), None);
        assert_eq!(parse_content("target-counter(foo attr(href), page)"), None);
        assert_eq!(
            parse_content("target-counter(attr(href), page, decimal, extra)"),
            None
        );
    }

    #[test]
    fn parses_leader_before_target_counter() {
        assert_eq!(
            parse_content("leader('.') target-counter(attr(href), page)"),
            Some(Some(vec![
                ContentItem::Leader(LeaderKind::Dots),
                ContentItem::TargetCounterPage(CounterStyle::Decimal),
            ]))
        );
        assert_eq!(
            parse_content("leader(\".\") target-counter(attr(href), page)"),
            Some(Some(vec![
                ContentItem::Leader(LeaderKind::Dots),
                ContentItem::TargetCounterPage(CounterStyle::Decimal),
            ]))
        );
        assert_eq!(
            parse_content("leader(\" \") target-counter(attr(href), page)"),
            Some(Some(vec![
                ContentItem::Leader(LeaderKind::Space),
                ContentItem::TargetCounterPage(CounterStyle::Decimal),
            ]))
        );
        // An unsupported leader value yields no item, like other unparsed functions.
        assert_eq!(
            parse_content("leader('*') target-counter(attr(href), page)"),
            Some(Some(vec![ContentItem::TargetCounterPage(
                CounterStyle::Decimal
            )]))
        );
        assert_eq!(parse_content("leader('*')"), None);
        assert_eq!(parse_content("leader('..')"), None);
        assert_eq!(parse_content("leader('')"), None);
        assert_eq!(parse_content("leader(.)"), None);
    }

    #[test]
    fn link_pseudo_rule_records_a_leading_leader() {
        let sheet = parse_sheet(
            ".toc a::after { content: leader('.') target-counter(attr(href), page); } \
             a.plain::after { content: ' ' target-counter(attr(href), page); }",
        );
        assert_eq!(sheet.link_pseudo.len(), 2);
        assert_eq!(sheet.link_pseudo[0].leader, Some(LeaderKind::Dots));
        assert_eq!(sheet.link_pseudo[1].leader, None);
    }

    #[test]
    fn caps_generated_content_items_and_text_length_and_flex_factors() {
        let long_str = format!("\"{}\"", "é".repeat(1000));
        let Some(Some(items)) = parse_content(&long_str) else {
            panic!("expected parsed content");
        };
        assert_eq!(items.len(), 1);
        let ContentItem::Text(text) = &items[0] else {
            panic!("expected text item");
        };
        assert!(text.len() <= MAX_CONTENT_TEXT_BYTES);

        let many = "counter(page) ".repeat(MAX_CONTENT_ITEMS + 20);
        let Some(Some(many_items)) = parse_content(&many) else {
            panic!("expected parsed items");
        };
        assert_eq!(many_items.len(), MAX_CONTENT_ITEMS);

        let sheet = parse_sheet(".huge { flex-grow: 1e300; flex-shrink: 1e300; }");
        let huge = sheet.resolve_box("div", &Attr::new("", vec!["huge".into()], vec![]), &[]);
        assert_eq!(huge.flex_grow, Some(MAX_FLEX_FACTOR));
        assert_eq!(huge.flex_shrink, Some(MAX_FLEX_FACTOR));
    }

    #[test]
    fn inline_style_preserves_valid_colors_when_later_declaration_is_invalid() {
        let style = inline_style(
            "color: red; color: bogus; background-color: #00ff00; background-color: nope",
        );
        assert_eq!(style.color, parse_color("red"));
        assert_eq!(style.background, parse_color("#00ff00"));

        let bg_shorthand = inline_style("background: blue; background: invalid");
        assert_eq!(bg_shorthand.background, parse_color("blue"));

        let bg_transparent =
            inline_style("background-color: #00ff00; background-color: transparent");
        assert_eq!(bg_transparent.background, None);

        let bg_multi_invalid =
            inline_style("background-color: #00ff00; background-color: red bogus");
        assert_eq!(bg_multi_invalid.background, parse_color("#00ff00"));

        let shorthand_multi_invalid = inline_style("background: #00ff00; background: red bogus");
        assert_eq!(shorthand_multi_invalid.background, parse_color("#00ff00"));

        let shorthand_transparent = inline_style("background: #00ff00; background: transparent");
        assert_eq!(shorthand_transparent.background, None);

        let trailing_slash = inline_style("background-color: lime; background: center /");
        assert_eq!(trailing_slash.background, parse_color("lime"));

        let leading_slash = inline_style("background-color: lime; background: / cover");
        assert_eq!(leading_slash.background, parse_color("lime"));

        let valid_slash_url = inline_style(
            "background-color: lime; background: url(https://example.com/a.png) center / cover red",
        );
        assert_eq!(valid_slash_url.background, parse_color("red"));
    }

    #[test]
    fn box_border_style_cascade_preserves_earlier_color_and_width() {
        let sheet = parse_sheet(
            "div { border: 2pt solid red; background-color: yellow; } \
             .box { border-style: solid; } \
             .clear { background-color: transparent; } \
             .badbg { background: center /; } \
             .noborder { border-style: none; }",
        );
        let default_color = [0.78, 0.80, 0.84];
        let box_rule = sheet.resolve_box("div", &Attr::new("", vec!["box".into()], vec![]), &[]);
        assert_eq!(
            box_rule.resolved_border(default_color),
            Some(([1.0, 0.0, 0.0], 2.0))
        );
        assert_eq!(box_rule.fill, Some(parse_color("yellow")));

        let bad_bg = sheet.resolve_box("div", &Attr::new("", vec!["badbg".into()], vec![]), &[]);
        assert_eq!(bad_bg.fill, Some(parse_color("yellow")));

        let clear_rule =
            sheet.resolve_box("div", &Attr::new("", vec!["clear".into()], vec![]), &[]);
        assert_eq!(clear_rule.fill, Some(None));

        let no_border =
            sheet.resolve_box("div", &Attr::new("", vec!["noborder".into()], vec![]), &[]);
        assert_eq!(no_border.resolved_border(default_color), None);
    }

    #[test]
    fn collects_the_distinct_font_family_names_of_the_sheet() {
        let sheet = parse_sheet(
            "body { font-family: \"Body Face\", serif } \
             p { font-family: Para Face, \"serif\" } \
             h1 { font-family: BODY FACE, sans-serif, inherit } \
             .note { font-family: Note Face } \
             @page { @top-left { font-family: Head Face } }",
        );
        assert_eq!(
            sheet.font_family_names(),
            ["Body Face", "Para Face", "serif", "Note Face", "Head Face"]
        );
        assert_eq!(
            sheet.body.family.unwrap().names,
            [
                FamilyName::Literal("Body Face".into()),
                FamilyName::Generic(GenericFamily::Serif)
            ]
        );
    }
}
