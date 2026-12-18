use super::*;

/// The declarations of one body/paragraph/heading rule that the engine uses.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in super::super) struct Rule {
    pub(in super::super) font_size: Option<Size>,
    /// A multiple of the font size.
    pub(in super::super) line_height: Option<f64>,
    pub(in super::super) margin_top: Option<Size>,
    pub(in super::super) margin_bottom: Option<Size>,
    pub(in super::super) color: Option<Rgb>,
    pub(in super::super) family: Option<FontFamily>,
    pub(in super::super) columns: Option<usize>,
    pub(in super::super) text_align: Option<Align>,
    pub(in super::super) direction: Option<Direction>,
    pub(in super::super) hyphens: Option<Hyphens>,
    pub(in super::super) protrusion: Option<bool>,
    pub(in super::super) expansion: Option<bool>,
    pub(in super::super) text_autospace: Option<TextAutospace>,
    pub(in super::super) text_spacing_trim: Option<TextSpacingTrim>,
    pub(in super::super) line_break: Option<LineBreakStrictness>,
    pub(in super::super) word_break: Option<WordBreak>,
    pub(in super::super) text_indent: Option<Size>,
    pub(in super::super) text_emphasis: Option<Option<EmphasisStyle>>,
    pub(in super::super) break_before: Option<BreakBefore>,
    pub(in super::super) break_inside: Option<BreakInside>,
    pub(in super::super) break_after: Option<BreakAfter>,
    pub(in super::super) string_set: Option<String>,
    pub(in super::super) display: Option<Display>,
    /// The CSS `page` property, as in [`BoxRule::page`].
    pub(in super::super) page: Option<Option<String>>,
}

pub(super) const MAX_VERTICAL_SHIFT: f64 = 720.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) enum VerticalAlign {
    Baseline,
    Middle,
    Top,
    Bottom,
    TextTop,
    TextBottom,
    Length(f64),
    Em(f64),
    LineHeight(f64),
}

impl VerticalAlign {
    pub(in super::super) fn parse(value: &str) -> Option<Self> {
        let value = value.trim().to_ascii_lowercase();
        weavon_ast::match_name! { value.as_str(),
            "baseline" => Some(VerticalAlign::Baseline),
            "middle" => Some(VerticalAlign::Middle),
            "top" => Some(VerticalAlign::Top),
            "bottom" => Some(VerticalAlign::Bottom),
            "text-top" => Some(VerticalAlign::TextTop),
            "text-bottom" => Some(VerticalAlign::TextBottom),
            _ => {
                if let Some(percent) = value.strip_suffix('%') {
                    let fraction = percent.trim().parse::<f64>().ok()? / 100.0;
                    return fraction
                        .is_finite()
                        .then_some(VerticalAlign::LineHeight(fraction));
                }
                if let Some(em) = value.strip_suffix("em") {
                    let factor = em.trim().parse::<f64>().ok()?;
                    return factor.is_finite().then_some(VerticalAlign::Em(factor));
                }
                if let Some(ex) = value.strip_suffix("ex") {
                    // The x-height is about half the font size without a
                    // font metric, so `ex` counts as `0.5em`.
                    let factor = ex.trim().parse::<f64>().ok()? * 0.5;
                    return factor.is_finite().then_some(VerticalAlign::Em(factor));
                }
                let points = parse_points(&value)?;
                points.is_finite().then_some(VerticalAlign::Length(points))
            }
        }
    }

    pub(in super::super) fn shift(self, font_size: f64, line_height: f64) -> f64 {
        let shift = match self {
            VerticalAlign::Length(points) => points,
            VerticalAlign::Em(factor) => factor * font_size,
            VerticalAlign::LineHeight(fraction) => fraction * line_height,
            _ => 0.0,
        };
        shift.clamp(-MAX_VERTICAL_SHIFT, MAX_VERTICAL_SHIFT)
    }
}

/// Box, flexbox, visual, and pagination declarations for divs and block elements.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in super::super) struct BoxRule {
    pub(in super::super) display: Option<Display>,
    pub(in super::super) flex_direction: Option<FlexDirection>,
    pub(in super::super) flex_wrap: Option<FlexWrap>,
    pub(in super::super) column_gap: Option<f64>,
    pub(in super::super) row_gap: Option<f64>,
    pub(in super::super) justify_content: Option<JustifyContent>,
    pub(in super::super) align_items: Option<AlignItems>,
    pub(in super::super) flex_grow: Option<f64>,
    pub(in super::super) flex_shrink: Option<f64>,
    pub(in super::super) flex_basis: Option<FlexBasis>,
    pub(in super::super) width: Option<FlexBasis>,
    pub(in super::super) min_width: Option<f64>,
    pub(in super::super) fill: Option<Option<Rgb>>,
    pub(in super::super) border_style: Option<bool>,
    pub(in super::super) border_color: Option<Option<Rgb>>,
    pub(in super::super) border_width: Option<f64>,
    pub(in super::super) border_radius: Option<f64>,
    pub(in super::super) pad_y: Option<f64>,
    pub(in super::super) pad_x: Option<f64>,
    pub(in super::super) margin_top: Option<Size>,
    pub(in super::super) margin_bottom: Option<Size>,
    pub(in super::super) font_size: Option<Size>,
    pub(in super::super) color: Option<Rgb>,
    pub(in super::super) bold: Option<bool>,
    pub(in super::super) italic: Option<bool>,
    pub(in super::super) family: Option<FontFamily>,
    pub(in super::super) vertical_align: Option<VerticalAlign>,
    pub(in super::super) underline: bool,
    pub(in super::super) strike: bool,
    pub(in super::super) break_before: Option<BreakBefore>,
    pub(in super::super) break_inside: Option<BreakInside>,
    pub(in super::super) break_after: Option<BreakAfter>,
    pub(in super::super) string_set: Option<String>,
    pub(in super::super) direction: Option<Direction>,
    /// The CSS `page` property: the page name that starts inside this box.
    /// `None` inherits; `Some(None)` is `page: auto`.
    pub(in super::super) page: Option<Option<String>>,
}

impl BoxRule {
    pub(in super::super) fn merge(&mut self, other: &BoxRule) {
        macro_rules! opt {
            ($($field:ident),*) => {
                $(if other.$field.is_some() {
                    self.$field = other.$field.clone();
                })*
            };
        }
        opt!(
            display,
            flex_direction,
            flex_wrap,
            column_gap,
            row_gap,
            justify_content,
            align_items,
            flex_grow,
            flex_shrink,
            flex_basis,
            width,
            min_width,
            fill,
            border_style,
            border_color,
            border_width,
            border_radius,
            pad_y,
            pad_x,
            margin_top,
            margin_bottom,
            font_size,
            color,
            bold,
            italic,
            family,
            vertical_align,
            break_before,
            break_inside,
            break_after,
            string_set,
            direction,
            page
        );
        self.underline |= other.underline;
        self.strike |= other.strike;
    }

    /// Resolves `border-style`, `border-color`, and `border-width` into a
    /// stroke when a visible border is active.
    pub(in super::super) fn resolved_border(&self, default_color: Rgb) -> Option<(Rgb, f64)> {
        if self.border_style == Some(false) || self.border_width == Some(0.0) {
            return None;
        }
        if self.border_style.is_none() && self.border_color.is_none() && self.border_width.is_none()
        {
            return None;
        }
        Some((
            self.border_color.flatten().unwrap_or(default_color),
            self.border_width.unwrap_or(0.75).clamp(0.25, 6.0),
        ))
    }

    pub(super) fn is_empty(&self) -> bool {
        *self == BoxRule::default()
    }
}

/// A parsed selector targeting a block element or div.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct BoxSelector {
    pub(in super::super) ancestor_class: Option<String>,
    pub(in super::super) tag: Option<String>,
    pub(in super::super) class: Option<String>,
    pub(in super::super) id: Option<String>,
}

impl BoxSelector {
    pub(super) fn specificity(&self) -> (u8, u8, u8) {
        (
            u8::from(self.id.is_some()),
            u8::from(self.class.is_some()) + u8::from(self.ancestor_class.is_some()),
            u8::from(self.tag.is_some()),
        )
    }

    pub(super) fn matches(&self, tag: &str, attr: &Attr, ancestor_classes: &[String]) -> bool {
        if let Some(req_tag) = &self.tag
            && !req_tag.eq_ignore_ascii_case(tag)
        {
            return false;
        }
        if let Some(req_id) = &self.id
            && attr.id.as_str() != req_id.as_str()
        {
            return false;
        }
        if let Some(req_class) = &self.class
            && !attr
                .classes
                .iter()
                .any(|c| c.as_str() == req_class.as_str())
        {
            return false;
        }
        if let Some(req_anc) = &self.ancestor_class
            && !ancestor_classes.iter().any(|c| c == req_anc)
        {
            return false;
        }
        true
    }
}

/// A stored box rule with its source order for specificity sorting.
#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct IndexedBoxRule {
    pub(in super::super) selector: BoxSelector,
    pub(in super::super) order: usize,
    pub(in super::super) rule: BoxRule,
}

/// Pseudo-element position on links (`::before` or `::after`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum LinkPseudoPos {
    Before,
    After,
}

/// A `::before` or `::after` rule matching internal/styled links, e.g.
/// `a.toc-link::after { content: " ... " target-counter(attr(href), page); }`.
#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct LinkPseudoRule {
    pub(in super::super) pos: LinkPseudoPos,
    pub(in super::super) ancestor_class: Option<String>,
    pub(in super::super) ancestor_id: Option<String>,
    pub(in super::super) link_class: Option<String>,
    pub(in super::super) internal_only: bool,
    pub(in super::super) content: Vec<ContentItem>,
    /// The first item of `content` when it is a `leader()`, which the layout
    /// draws as a stretched fill up to the page number.
    pub(in super::super) leader: Option<LeaderKind>,
    pub(in super::super) color: Option<Rgb>,
    pub(in super::super) bold: Option<bool>,
    pub(in super::super) italic: Option<bool>,
    pub(in super::super) font_size: Option<Size>,
}

impl LinkPseudoRule {
    pub(in super::super) fn matches(
        &self,
        pos: LinkPseudoPos,
        link_attr: &Attr,
        is_internal: bool,
        ancestor_classes: &[String],
        ancestor_ids: &[String],
    ) -> bool {
        if self.pos != pos {
            return false;
        }
        if (self.internal_only || self.uses_target_counter()) && !is_internal {
            return false;
        }
        if let Some(cls) = &self.link_class
            && !link_attr.classes.iter().any(|c| c.as_str() == cls.as_str())
        {
            return false;
        }
        if let Some(anc) = &self.ancestor_class
            && !ancestor_classes.iter().any(|c| c == anc)
        {
            return false;
        }
        if let Some(anc_id) = &self.ancestor_id
            && !ancestor_ids.iter().any(|id| id == anc_id)
        {
            return false;
        }
        true
    }

    pub(in super::super) fn uses_target_counter(&self) -> bool {
        self.content
            .iter()
            .any(|item| matches!(item, ContentItem::TargetCounterPage(_)))
    }
}
