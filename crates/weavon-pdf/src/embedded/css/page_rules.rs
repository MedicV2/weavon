use super::*;

/// The six standard CSS Paged Media margin-box positions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in super::super) enum MarginBoxPos {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl MarginBoxPos {
    pub(in super::super) fn index(self) -> usize {
        match self {
            MarginBoxPos::TopLeft => 0,
            MarginBoxPos::TopCenter => 1,
            MarginBoxPos::TopRight => 2,
            MarginBoxPos::BottomLeft => 3,
            MarginBoxPos::BottomCenter => 4,
            MarginBoxPos::BottomRight => 5,
        }
    }

    pub(super) fn parse(at_rule: &str) -> Option<Self> {
        weavon_ast::match_name! { at_rule.trim().to_ascii_lowercase().as_str(),
            "@top-left" => Some(MarginBoxPos::TopLeft),
            "@top-center" => Some(MarginBoxPos::TopCenter),
            "@top-right" => Some(MarginBoxPos::TopRight),
            "@bottom-left" => Some(MarginBoxPos::BottomLeft),
            "@bottom-center" => Some(MarginBoxPos::BottomCenter),
            "@bottom-right" => Some(MarginBoxPos::BottomRight),
            _ => None,
        }
    }
}

/// How `string(name, policy)` picks a value when set multiple times on a page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) enum StringPolicy {
    #[default]
    First,
    Last,
    Start,
}

/// The counter style of `counter(page, style)` and `target-counter(..., page, style)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) enum CounterStyle {
    #[default]
    Decimal,
    UpperRoman,
    LowerRoman,
    UpperAlpha,
    LowerAlpha,
}

impl CounterStyle {
    /// Parses a CSS `counter-style` name. `None` for names the engine does not format.
    pub(in super::super) fn parse(name: &str) -> Option<Self> {
        weavon_ast::match_name! { name.trim().to_ascii_lowercase().as_str(),
            "decimal" => Some(CounterStyle::Decimal),
            "upper-roman" => Some(CounterStyle::UpperRoman),
            "lower-roman" => Some(CounterStyle::LowerRoman),
            "upper-alpha" | "upper-latin" => Some(CounterStyle::UpperAlpha),
            "lower-alpha" | "lower-latin" => Some(CounterStyle::LowerAlpha),
            _ => None,
        }
    }

    /// Formats a one-based counter value, e.g. `4` as `IV` in upper roman.
    pub(in super::super) fn format(self, value: u64) -> String {
        match self {
            CounterStyle::Decimal => value.to_string(),
            CounterStyle::UpperRoman => roman(value).to_ascii_uppercase(),
            CounterStyle::LowerRoman => roman(value),
            CounterStyle::UpperAlpha => alpha(value).to_ascii_uppercase(),
            CounterStyle::LowerAlpha => alpha(value),
        }
    }
}

/// Formats a one-based value in the roman style. Values outside 1..=3999 use
/// the decimal form, as CSS counter styles do when the range does not cover them.
pub(super) fn roman(value: u64) -> String {
    const NUMERALS: [(u64, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    if !(1..=3999).contains(&value) {
        return value.to_string();
    }
    let mut rest = value;
    let mut out = String::new();
    for (amount, numeral) in NUMERALS {
        while rest >= amount {
            out.push_str(numeral);
            rest -= amount;
        }
    }
    out
}

/// Formats a one-based value in the repeating alphabetic style: `1` is `a`,
/// `26` is `z`, `27` is `aa`.
pub(super) fn alpha(value: u64) -> String {
    if value == 0 {
        return "0".to_owned();
    }
    let mut out = String::new();
    let mut n = value;
    while n > 0 {
        let digit = u32::try_from((n - 1) % 26).unwrap_or(0);
        out.push(char::from(b'a' + u8::try_from(digit).unwrap_or(0)));
        n = (n - 1) / 26;
    }
    out.chars().rev().collect()
}

/// The glyph that fills the gap before a table of contents page number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum LeaderKind {
    /// `leader('.')` fills the gap with evenly spaced dots.
    Dots,
    /// `leader(" ")` fills the gap with spaces.
    Space,
}

/// One token in a CSS `content:` expression.
#[derive(Clone, Debug, PartialEq)]
pub(in super::super) enum ContentItem {
    Text(String),
    CounterPage(CounterStyle),
    CounterPages,
    /// `counter(group-pages)`: the page count of the current named page
    /// group. This is a Weavon extension with no CSS specification.
    CounterGroupPages,
    StringRef(String, StringPolicy),
    TargetCounterPage(CounterStyle),
    Leader(LeaderKind),
}

/// Declarations of one `@top-*` / `@bottom-*` margin box.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in super::super) struct MarginBoxRule {
    /// `None` = inherit; `Some(None)` = `content: none`/`normal`;
    /// `Some(Some(items))` = explicit content list (empty list = `""`).
    pub(in super::super) content: Option<Option<Vec<ContentItem>>>,
    pub(in super::super) font_size: Option<Size>,
    pub(in super::super) color: Option<Rgb>,
    pub(in super::super) bold: Option<bool>,
    pub(in super::super) italic: Option<bool>,
    pub(in super::super) family: Option<FontFamily>,
    pub(in super::super) text_align: Option<Align>,
    pub(in super::super) border_top: Option<Option<(Rgb, f64)>>,
    pub(in super::super) border_bottom: Option<Option<(Rgb, f64)>>,
}

impl MarginBoxRule {
    pub(in super::super) fn merge(&mut self, other: &MarginBoxRule) {
        if other.content.is_some() {
            self.content = other.content.clone();
        }
        if other.font_size.is_some() {
            self.font_size = other.font_size;
        }
        if other.color.is_some() {
            self.color = other.color;
        }
        if other.bold.is_some() {
            self.bold = other.bold;
        }
        if other.italic.is_some() {
            self.italic = other.italic;
        }
        if other.family.is_some() {
            self.family.clone_from(&other.family);
        }
        if other.text_align.is_some() {
            self.text_align = other.text_align;
        }
        if other.border_top.is_some() {
            self.border_top = other.border_top;
        }
        if other.border_bottom.is_some() {
            self.border_bottom = other.border_bottom;
        }
    }
}

/// Declarations and margin boxes of one `@page` selector (`default`, `:first`,
/// `:left`, or `:right`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(in super::super) struct PageRule {
    pub(in super::super) size: Option<PageSize>,
    pub(in super::super) margin_top: Option<f64>,
    pub(in super::super) margin_right: Option<f64>,
    pub(in super::super) margin_bottom: Option<f64>,
    pub(in super::super) margin_left: Option<f64>,
    /// The `counter-reset: page N` value, which restarts the page counter.
    pub(in super::super) page_counter_start: Option<u64>,
    pub(in super::super) boxes: [Option<MarginBoxRule>; 6],
}

impl PageRule {
    pub(in super::super) fn merge(&mut self, other: &PageRule) {
        if other.size.is_some() {
            self.size = other.size;
        }
        if other.page_counter_start.is_some() {
            self.page_counter_start = other.page_counter_start;
        }
        if other.margin_top.is_some() {
            self.margin_top = other.margin_top;
        }
        if other.margin_right.is_some() {
            self.margin_right = other.margin_right;
        }
        if other.margin_bottom.is_some() {
            self.margin_bottom = other.margin_bottom;
        }
        if other.margin_left.is_some() {
            self.margin_left = other.margin_left;
        }
        for (dst, src) in self.boxes.iter_mut().zip(&other.boxes) {
            if let Some(src_box) = src {
                match dst {
                    Some(dst_box) => dst_box.merge(src_box),
                    None => *dst = Some(src_box.clone()),
                }
            }
        }
    }
}

/// Resolved page size and four-sided margins without margin-box rules.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in super::super) struct PageDims {
    pub(in super::super) size: Option<PageSize>,
    pub(in super::super) margin_top: Option<f64>,
    pub(in super::super) margin_right: Option<f64>,
    pub(in super::super) margin_bottom: Option<f64>,
    pub(in super::super) margin_left: Option<f64>,
}

/// The page rules of one named page group (`@page <name>` and its
/// `:first`, `:left`, `:right` and `:nth(1 of <name>)` variants).
#[derive(Clone, Debug, Default, PartialEq)]
pub(in super::super) struct NamedPageRules {
    pub(in super::super) base: PageRule,
    pub(in super::super) first: PageRule,
    pub(in super::super) left: PageRule,
    pub(in super::super) right: PageRule,
    /// `@page :nth(An+B of <name>)`, merged over the other rules.
    pub(in super::super) nth: Vec<(NthOf, PageRule)>,
}

/// The `An+B` of a `:nth(An+B of <name>)` page selector, applied to the
/// 1-based position of the page inside its named group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) struct NthOf {
    pub(in super::super) a: i64,
    pub(in super::super) b: i64,
}

impl NthOf {
    pub(super) fn matches(self, position: usize) -> bool {
        let (a, b) = (i128::from(self.a), i128::from(self.b));
        let diff = i128::try_from(position).unwrap_or(i128::MAX) - b;
        match a {
            0 => diff == 0,
            _ => diff % a == 0 && diff / a >= 0,
        }
    }
}

/// All `@page` pseudo-class rules in specificity order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in super::super) struct PageRules {
    pub(in super::super) default: PageRule,
    pub(in super::super) first: PageRule,
    pub(in super::super) left: PageRule,
    pub(in super::super) right: PageRule,
    /// Named page rules, sorted by name.
    pub(in super::super) named: Vec<(String, NamedPageRules)>,
    /// `@page :nth(An+B of <name>)` rules, in source order.
    pub(in super::super) nth: Vec<(NthOf, Option<String>, PageRule)>,
}

/// The named page group of one page: its name and 1-based position in the group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) struct PageGroup<'a> {
    pub(in super::super) name: Option<&'a str>,
    pub(in super::super) position: usize,
}

impl PageRules {
    /// Returns the rules of the named group `name`.
    pub(in super::super) fn named_rule(&self, name: &str) -> Option<&NamedPageRules> {
        self.named
            .binary_search_by(|(k, _)| k.as_str().cmp(name))
            .ok()
            .map(|i| &self.named[i].1)
    }

    /// The bucket that stores the rules of the named group `name`.
    pub(in super::super) fn named_rule_mut(&mut self, name: &str) -> &mut NamedPageRules {
        match self.named.binary_search_by(|(k, _)| k.as_str().cmp(name)) {
            Ok(i) => &mut self.named[i].1,
            Err(i) => {
                self.named
                    .insert(i, (name.to_owned(), NamedPageRules::default()));
                &mut self.named[i].1
            }
        }
    }

    /// Resolves only page size and margins for 0-based `page_index` with zero
    /// heap allocations.
    pub(in super::super) fn page_dims(&self, page_index: usize, group: PageGroup<'_>) -> PageDims {
        let parity = if page_index.is_multiple_of(2) {
            &self.right
        } else {
            &self.left
        };
        let first = (page_index == 0).then_some(&self.first);
        let named = group.name.and_then(|name| self.named_rule(name));
        let named_first = named.filter(|_| group.position == 1);
        let pick = |f: fn(&PageRule) -> Option<f64>| {
            named_first
                .and_then(|r| f(&r.first))
                .or_else(|| {
                    named.and_then(|r| {
                        f(if page_index.is_multiple_of(2) {
                            &r.right
                        } else {
                            &r.left
                        })
                    })
                })
                .or_else(|| named.and_then(|r| f(&r.base)))
                .or_else(|| first.and_then(f))
                .or_else(|| f(parity))
                .or_else(|| f(&self.default))
        };
        let size = named_first
            .and_then(|r| r.first.size)
            .or_else(|| {
                named.and_then(|r| {
                    if page_index.is_multiple_of(2) {
                        r.right.size
                    } else {
                        r.left.size
                    }
                })
            })
            .or_else(|| named.and_then(|r| r.base.size))
            .or_else(|| first.and_then(|r| r.size))
            .or(parity.size)
            .or(self.default.size);
        PageDims {
            size,
            margin_top: pick(|r| r.margin_top),
            margin_right: pick(|r| r.margin_right),
            margin_bottom: pick(|r| r.margin_bottom),
            margin_left: pick(|r| r.margin_left),
        }
    }

    /// Resolves the effective `@page` rule for 0-based `page_index`:
    /// `@page` < named rule < `@page :left` (even) / `@page :right` (odd) <
    /// `@page :first` < `:nth(An+B of <name>)`.
    pub(in super::super) fn resolve(&self, page_index: usize, group: PageGroup<'_>) -> PageRule {
        let mut out = self.default.clone();
        if let Some(named) = group.name.and_then(|name| self.named_rule(name)) {
            out.merge(&named.base);
            if page_index.is_multiple_of(2) {
                out.merge(&named.right);
            } else {
                out.merge(&named.left);
            }
            if group.position == 1 {
                out.merge(&named.first);
            }
            for (nth, rule) in &named.nth {
                if nth.matches(group.position) {
                    out.merge(rule);
                }
            }
        }
        if page_index.is_multiple_of(2) {
            // 1-based page 1, 3, 5, ... are right-hand (recto) pages.
            out.merge(&self.right);
        } else {
            // 1-based page 2, 4, 6, ... are left-hand (verso) pages.
            out.merge(&self.left);
        }
        if page_index == 0 {
            out.merge(&self.first);
        }
        for (nth, name, rule) in &self.nth {
            if name.as_deref() == group.name && nth.matches(group.position) {
                out.merge(rule);
            }
        }
        out
    }
}
