use super::*;

/// Parses a CSS or HTML `direction` value (`rtl` or `ltr`).
pub(in super::super) fn parse_direction(value: &str) -> Option<Direction> {
    match value.trim().to_ascii_lowercase().as_str() {
        "rtl" => Some(Direction::Rtl),
        "ltr" => Some(Direction::Ltr),
        _ => None,
    }
}

/// Applies box, flex, visual, and break declarations into a [`BoxRule`].
pub(in super::super) fn parse_box_declarations(decls: &[(String, String)], out: &mut BoxRule) {
    for (name, value) in decls {
        let lower = value.to_ascii_lowercase();
        weavon_ast::match_name! { name.as_str(),
            "display" | "flex-direction" | "flex-wrap" | "flex-flow" | "justify-content"
            | "align-items" | "flex" | "flex-grow" | "flex-shrink" | "flex-basis" => {
                apply_flex_property(name, value, &lower, out);
            },
            "direction" => {
                out.direction = parse_direction(value).or(out.direction);
            },
            "page" => out.page = parse_page_name(value).or_else(|| out.page.clone()),
            "gap" | "grid-gap" => {
                let parts: Vec<f64> = value
                    .split_whitespace()
                    .take(2)
                    .filter_map(parse_non_neg_pts)
                    .collect();
                match parts[..] {
                    [both] => {
                        out.row_gap = Some(both);
                        out.column_gap = Some(both);
                    }
                    [row, col] => {
                        out.row_gap = Some(row);
                        out.column_gap = Some(col);
                    }
                    _ => {}
                }
            },
            "column-gap" => {
                if let Some(pts) = parse_non_neg_pts(value) {
                    out.column_gap = Some(pts);
                }
            },
            "row-gap" => {
                if let Some(pts) = parse_non_neg_pts(value) {
                    out.row_gap = Some(pts);
                }
            },
            "width" => {
                if let Some(basis) = parse_flex_basis(value) {
                    out.width = Some(basis);
                }
            },
            "min-width" => {
                if let Some(pts) = parse_non_neg_pts(value) {
                    out.min_width = Some(pts);
                }
            },
            "vertical-align" => {
                out.vertical_align = VerticalAlign::parse(value).or(out.vertical_align);
            },
            "background" => {
                if let Some(color) = parse_background_shorthand(value) {
                    out.fill = Some(color);
                }
            },
            "background-color" => {
                if let Some(color) = parse_background_color(value) {
                    out.fill = Some(color);
                }
            },
            "border" | "border-color" | "border-width" | "border-style" | "border-radius" => {
                apply_border_property(name, value, &lower, out);
            },
            "padding" => {
                if let Some((py, px)) = parse_padding_value(value) {
                    out.pad_y = Some(py);
                    out.pad_x = Some(px);
                }
            },
            "padding-top" | "padding-bottom" => {
                if let Some(pts) = parse_non_neg_pts(value) {
                    out.pad_y = Some(pts);
                }
            },
            "padding-left" | "padding-right" => {
                if let Some(pts) = parse_non_neg_pts(value) {
                    out.pad_x = Some(pts);
                }
            },
            "margin" => {
                let parts: Vec<&str> = value.split_whitespace().collect();
                let top = parts.first().copied().and_then(size);
                let bottom = match parts.len() {
                    3 | 4 => parts.get(2).copied().and_then(size),
                    _ => top,
                };
                out.margin_top = top.or(out.margin_top);
                out.margin_bottom = bottom.or(out.margin_bottom);
            },
            "margin-top" => out.margin_top = size(value).or(out.margin_top),
            "margin-bottom" => out.margin_bottom = size(value).or(out.margin_bottom),
            "font-size" => out.font_size = size(value).or(out.font_size),
            "color" => out.color = parse_color(value).or(out.color),
            "font-weight" => {
                out.bold = Some(
                    matches!(lower.as_str(), "bold" | "bolder")
                        || lower.parse::<u32>().is_ok_and(|weight| weight >= 600),
                );
            },
            "font-style" => out.italic = Some(lower == "italic" || lower == "oblique"),
            "font-family" => out.family = FontFamily::parse(value).or(out.family.take()),
            "text-decoration" | "text-decoration-line" => {
                out.underline |= lower.contains("underline");
                out.strike |= lower.contains("line-through");
            },
            "break-before" | "page-break-before" => {
                out.break_before = parse_break_before(value).or(out.break_before);
            },
            "break-inside" | "page-break-inside" => {
                out.break_inside = parse_break_inside(value).or(out.break_inside);
            },
            "break-after" | "page-break-after" => {
                out.break_after = parse_break_after(value).or(out.break_after);
            },
            "string-set" => {
                out.string_set = parse_string_set(value).or_else(|| out.string_set.clone());
            },
            _ => {}
        }
    }
}

fn apply_flex_property(name: &str, value: &str, lower: &str, out: &mut BoxRule) {
    weavon_ast::match_name! { name,
        "display" => weavon_ast::match_name! { lower,
            "flex" | "inline-flex" => out.display = Some(Display::Flex),
            "block" | "inline" | "inline-block" => out.display = Some(Display::Block),
            "none" => out.display = Some(Display::None),
            _ => {}
        },
        "flex-direction" => match lower {
            "row" => out.flex_direction = Some(FlexDirection::Row),
            "column" => out.flex_direction = Some(FlexDirection::Column),
            _ => {}
        },
        "flex-wrap" => match lower {
            "wrap" => out.flex_wrap = Some(FlexWrap::Wrap),
            "nowrap" => out.flex_wrap = Some(FlexWrap::Nowrap),
            _ => {}
        },
        "flex-flow" => {
            for tok in lower.split_whitespace() {
                weavon_ast::match_name! { tok,
                    "row" => out.flex_direction = Some(FlexDirection::Row),
                    "column" => out.flex_direction = Some(FlexDirection::Column),
                    "wrap" => out.flex_wrap = Some(FlexWrap::Wrap),
                    "nowrap" => out.flex_wrap = Some(FlexWrap::Nowrap),
                    _ => {}
                }
            }
        },
        "justify-content" => weavon_ast::match_name! { lower,
            "flex-start" | "start" | "left" => {
                out.justify_content = Some(JustifyContent::FlexStart);
            },
            "center" => out.justify_content = Some(JustifyContent::Center),
            "flex-end" | "end" | "right" => {
                out.justify_content = Some(JustifyContent::FlexEnd);
            },
            "space-between" => out.justify_content = Some(JustifyContent::SpaceBetween),
            "space-around" => out.justify_content = Some(JustifyContent::SpaceAround),
            "space-evenly" => out.justify_content = Some(JustifyContent::SpaceEvenly),
            _ => {}
        },
        "align-items" => weavon_ast::match_name! { lower,
            "stretch" => out.align_items = Some(AlignItems::Stretch),
            "flex-start" | "start" => out.align_items = Some(AlignItems::FlexStart),
            "flex-end" | "end" => out.align_items = Some(AlignItems::FlexEnd),
            "center" => out.align_items = Some(AlignItems::Center),
            _ => {}
        },
        "flex" => apply_flex_shorthand(value, out),
        "flex-grow" => {
            if let Ok(v) = lower.parse::<f64>()
                && v.is_finite()
                && v >= 0.0
            {
                out.flex_grow = Some(v.clamp(0.0, MAX_FLEX_FACTOR));
            }
        },
        "flex-shrink" => {
            if let Ok(v) = lower.parse::<f64>()
                && v.is_finite()
                && v >= 0.0
            {
                out.flex_shrink = Some(v.clamp(0.0, MAX_FLEX_FACTOR));
            }
        },
        "flex-basis" => {
            if let Some(basis) = parse_flex_basis(value) {
                out.flex_basis = Some(basis);
            }
        },
        _ => {}
    }
}

fn apply_border_property(name: &str, value: &str, lower: &str, out: &mut BoxRule) {
    weavon_ast::match_name! { name,
        "border" => {
            if let Some(parsed) = parse_border_value(value) {
                match parsed {
                    Some((color, width)) => {
                        out.border_style = Some(true);
                        out.border_color = Some(color);
                        out.border_width = Some(width);
                    }
                    None => {
                        out.border_style = Some(false);
                        out.border_color = Some(None);
                        out.border_width = Some(0.75);
                    }
                }
            }
        },
        "border-color" => {
            if let Some(color) = parse_color(value) {
                out.border_color = Some(Some(color));
            }
        },
        "border-width" => {
            if let Some(pts) = parse_non_neg_pts(value) {
                out.border_width = Some(if pts == 0.0 {
                    0.0
                } else {
                    pts.clamp(0.25, 6.0)
                });
            }
        },
        "border-style" => {
            if matches!(lower, "none" | "hidden") {
                out.border_style = Some(false);
            } else if weavon_ast::is_name!(
                lower,
                "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset"
            ) {
                out.border_style = Some(true);
            }
        },
        "border-radius" => {
            if let Some(pts) = value.split_whitespace().next().and_then(parse_non_neg_pts) {
                out.border_radius = Some(pts.clamp(0.0, 36.0));
            }
        },
        _ => {}
    }
}

pub(super) fn apply_flex_shorthand(value: &str, out: &mut BoxRule) {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    weavon_ast::match_name! { lower.as_str(),
        "none" => {
            out.flex_grow = Some(0.0);
            out.flex_shrink = Some(0.0);
            out.flex_basis = Some(FlexBasis::Auto);
            return;
        },
        "auto" => {
            out.flex_grow = Some(1.0);
            out.flex_shrink = Some(1.0);
            out.flex_basis = Some(FlexBasis::Auto);
            return;
        },
        "initial" => {
            out.flex_grow = Some(0.0);
            out.flex_shrink = Some(1.0);
            out.flex_basis = Some(FlexBasis::Auto);
            return;
        },
        _ => {}
    }
    let tokens = split_tokens(trimmed);
    let mut nums = Vec::new();
    let mut basis: Option<FlexBasis> = None;
    for tok in tokens {
        if let Ok(n) = tok.parse::<f64>()
            && n.is_finite()
            && n >= 0.0
            && nums.len() < 2
        {
            nums.push(n.clamp(0.0, MAX_FLEX_FACTOR));
        } else if let Some(b) = parse_flex_basis(tok) {
            basis = Some(b);
        }
    }
    match (nums.as_slice(), basis) {
        ([grow], None) => {
            out.flex_grow = Some(*grow);
            out.flex_shrink = Some(1.0);
            out.flex_basis = Some(FlexBasis::Percent(0.0));
        }
        ([grow], Some(b)) => {
            out.flex_grow = Some(*grow);
            out.flex_shrink = Some(1.0);
            out.flex_basis = Some(b);
        }
        ([grow, shrink], None) => {
            out.flex_grow = Some(*grow);
            out.flex_shrink = Some(*shrink);
            out.flex_basis = Some(FlexBasis::Percent(0.0));
        }
        ([grow, shrink], Some(b)) => {
            out.flex_grow = Some(*grow);
            out.flex_shrink = Some(*shrink);
            out.flex_basis = Some(b);
        }
        ([], Some(b)) => {
            out.flex_grow = Some(1.0);
            out.flex_shrink = Some(1.0);
            out.flex_basis = Some(b);
        }
        _ => {}
    }
}

/// Parses `auto`, `<length>`, `<percent>`, or `calc(<percent> +/- <length>)`.
pub(in super::super) fn parse_flex_basis(value: &str) -> Option<FlexBasis> {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower == "auto" {
        return Some(FlexBasis::Auto);
    }
    if let Some(inner) = lower
        .strip_prefix("calc(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return parse_calc_basis(inner);
    }
    if let Some(pct) = lower.strip_suffix('%') {
        let p: f64 = pct.trim().parse().ok()?;
        return (p.is_finite() && p >= 0.0).then_some(FlexBasis::Percent(p / 100.0));
    }
    parse_non_neg_pts(&lower).map(FlexBasis::Points)
}

pub(super) fn parse_calc_basis(inner: &str) -> Option<FlexBasis> {
    let tokens: Vec<&str> = inner.split_whitespace().collect();
    let [t0, t1, t2] = tokens.as_slice() else {
        return None;
    };
    let sign = match *t1 {
        "+" => 1.0,
        "-" => -1.0,
        _ => return None,
    };
    let pct = t0
        .strip_suffix('%')?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)?;
    let offset = parse_non_neg_pts(t2)?;
    Some(FlexBasis::Calc {
        percent: pct / 100.0,
        offset_pt: sign * offset,
    })
}

pub(super) fn parse_break_before(value: &str) -> Option<BreakBefore> {
    weavon_ast::match_name! { value.trim().to_ascii_lowercase().as_str(),
        "auto" => Some(BreakBefore::Auto),
        "page" | "always" => Some(BreakBefore::Page),
        "left" => Some(BreakBefore::Left),
        "right" => Some(BreakBefore::Right),
        _ => None,
    }
}

pub(super) fn parse_break_inside(value: &str) -> Option<BreakInside> {
    weavon_ast::match_name! { value.trim().to_ascii_lowercase().as_str(),
        "auto" => Some(BreakInside::Auto),
        "avoid" | "avoid-page" => Some(BreakInside::Avoid),
        _ => None,
    }
}

pub(super) fn parse_break_after(value: &str) -> Option<BreakAfter> {
    weavon_ast::match_name! { value.trim().to_ascii_lowercase().as_str(),
        "auto" => Some(BreakAfter::Auto),
        "avoid" | "avoid-page" => Some(BreakAfter::Avoid),
        "page" | "always" => Some(BreakAfter::Page),
        _ => None,
    }
}

pub(super) fn parse_border_value(value: &str) -> Option<Option<(Option<Rgb>, f64)>> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if weavon_ast::is_name!(lower.as_str(), "none" | "hidden" | "false") {
        return Some(None);
    }
    if matches!(lower.as_str(), "true" | "yes") {
        return Some(Some((None, 0.75)));
    }
    let mut width: Option<f64> = None;
    let mut color: Option<Rgb> = None;
    let mut saw_style = false;
    for tok in split_tokens(trimmed) {
        let lower_tok = tok.to_ascii_lowercase();
        if matches!(lower_tok.as_str(), "none" | "hidden") {
            return Some(None);
        }
        if weavon_ast::is_name!(
            lower_tok.as_str(),
            "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset"
        ) {
            saw_style = true;
            continue;
        }
        weavon_ast::match_name! { lower_tok.as_str(),
            "thin" => {
                width = Some(0.5);
                continue;
            },
            "medium" => {
                width = Some(1.0);
                continue;
            },
            "thick" => {
                width = Some(2.0);
                continue;
            },
            _ => {}
        }
        if let Some(pts) = parse_non_neg_pts(tok) {
            width = Some(pts);
            continue;
        }
        if let Some(rgb) = parse_color(tok) {
            color = Some(rgb);
        }
    }
    if width == Some(0.0) {
        return Some(None);
    }
    if width.is_none() && color.is_none() && !saw_style {
        return None;
    }
    let w = width.unwrap_or(0.75).clamp(0.25, 6.0);
    Some(Some((color, w)))
}

pub(in super::super) fn parse_padding_value(value: &str) -> Option<(f64, f64)> {
    let tokens = split_tokens(value);
    if tokens.is_empty() || tokens.len() > 4 {
        return None;
    }
    let parts: Vec<f64> = tokens
        .into_iter()
        .map(parse_non_neg_pts)
        .collect::<Option<_>>()?;
    match parts[..] {
        [all] => Some((all, all)),
        [vert, horiz] => Some((vert, horiz)),
        [top, horiz, bottom] => Some(((top + bottom) / 2.0, horiz)),
        [top, right, bottom, left] => Some(((top + bottom) / 2.0, (left + right) / 2.0)),
        _ => None,
    }
}

pub(super) fn parse_hanging_punctuation(value: &str) -> Option<bool> {
    let lower = value.trim().to_ascii_lowercase();
    if lower == "none" || lower == "false" || lower == "off" {
        return Some(false);
    }
    if lower.split_whitespace().any(|tok| {
        weavon_ast::is_name!(
            tok,
            "first" | "last" | "force-end" | "allow-end" | "auto" | "true" | "on"
        )
    }) {
        return Some(true);
    }
    None
}

pub(in super::super) fn parse_bool_flag(value: &str) -> Option<bool> {
    weavon_ast::match_name! { value.trim().to_ascii_lowercase().as_str(),
        "true" | "yes" | "on" | "1" | "auto" => Some(true),
        "false" | "no" | "off" | "0" | "none" => Some(false),
        _ => None,
    }
}
