use super::*;
use weavon_ast::slicing::SliceExt as _;

/// Parses `background-color` (`transparent` clears the fill; invalid or
/// multi-token values return `None` so earlier declarations remain intact).
pub(super) fn parse_background_color(value: &str) -> Option<Option<Rgb>> {
    let trimmed = value.trim();
    if trimmed.eq_ignore_ascii_case("transparent") {
        return Some(None);
    }
    parse_color(trimmed).map(Some)
}

pub(super) fn is_bg_position_token(lower: &str) -> bool {
    if weavon_ast::is_name!(lower, "left" | "right" | "top" | "bottom" | "center") {
        return true;
    }
    if let Some(pct) = lower.strip_suffix('%') {
        return pct.parse::<f64>().is_ok_and(f64::is_finite);
    }
    parse_non_neg_pts(lower.strip_prefix('-').unwrap_or(lower)).is_some()
}

pub(super) fn is_bg_size_token(lower: &str) -> bool {
    if weavon_ast::is_name!(lower, "cover" | "contain" | "auto") {
        return true;
    }
    if let Some(pct) = lower.strip_suffix('%') {
        return pct
            .parse::<f64>()
            .is_ok_and(|value| value.is_finite() && value >= 0.0);
    }
    parse_non_neg_pts(lower).is_some()
}

pub(super) fn is_bg_image_fn(lower: &str) -> bool {
    if let Some((name, _)) = lower.split_once('(')
        && lower.ends_with(')')
    {
        return weavon_ast::is_name!(
            name,
            "url"
                | "image-set"
                | "linear-gradient"
                | "radial-gradient"
                | "conic-gradient"
                | "repeating-linear-gradient"
                | "repeating-radial-gradient"
                | "repeating-conic-gradient"
        );
    }
    false
}

pub(super) fn is_background_shorthand_token(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    if is_bg_image_fn(&lower) {
        return true;
    }
    if weavon_ast::is_name!(
        lower.as_str(),
        "none"
            | "no-repeat"
            | "repeat"
            | "repeat-x"
            | "repeat-y"
            | "space"
            | "round"
            | "scroll"
            | "fixed"
            | "local"
            | "border-box"
            | "padding-box"
            | "content-box"
    ) || is_bg_position_token(&lower)
        || is_bg_size_token(&lower)
    {
        return true;
    }
    if let Some((pos, size)) = lower.split_once('/') {
        return !size.contains('/') && is_bg_position_token(pos) && is_bg_size_token(size);
    }
    false
}

/// Parses a `background` shorthand declaration, rejecting declarations with
/// unknown tokens, malformed `/` position-size separators, or duplicate colors.
pub(super) fn parse_background_shorthand(value: &str) -> Option<Option<Rgb>> {
    let tokens = split_tokens(value);
    if tokens.is_empty() {
        return None;
    }
    let mut color: Option<Option<Rgb>> = None;
    let mut saw_slash = false;
    for (i, &tok) in tokens.iter().enumerate() {
        if tok == "/" {
            if saw_slash || i == 0 || i + 1 >= tokens.len() {
                return None;
            }
            let prev = tokens.at(i - 1).to_ascii_lowercase();
            let next = tokens.at(i + 1).to_ascii_lowercase();
            if !is_bg_position_token(&prev) || !is_bg_size_token(&next) {
                return None;
            }
            saw_slash = true;
            continue;
        }
        let lower = tok.to_ascii_lowercase();
        if !is_bg_image_fn(&lower) && lower.contains('/') {
            if saw_slash {
                return None;
            }
            saw_slash = true;
        }
        if let Some(parsed) = parse_background_color(tok) {
            if color.is_some() {
                return None;
            }
            color = Some(parsed);
        } else if !is_background_shorthand_token(tok) {
            return None;
        }
    }
    Some(color.flatten())
}

/// Parses a finite numeric or percentage CSS color channel with no embedded
/// whitespace.
pub(super) fn parse_finite_channel(part: &str) -> Option<f64> {
    if part.is_empty() || part.chars().any(char::is_whitespace) {
        return None;
    }
    let parsed = match part.strip_suffix('%') {
        Some(percent) => percent.parse::<f64>().ok()? / 100.0,
        None => part.parse::<f64>().ok()? / 255.0,
    };
    parsed.is_finite().then_some(parsed)
}

/// Parses a CSS color: `#rgb`, `#rrggbb`, `rgb(r, g, b)` or a common name.
/// Rejects malformed `rgb`/`rgba` channel syntax and non-finite components.
pub(in super::super) fn parse_color(value: &str) -> Option<Rgb> {
    let value = value.trim().to_ascii_lowercase();
    if let Some(hex) = value.strip_prefix('#') {
        let mut digits = [0.0f64; 8];
        let mut n = 0usize;
        for c in hex.chars() {
            if n == 8 {
                return None;
            }
            digits[n] = f64::from(c.to_digit(16)?);
            n += 1;
        }
        return match &digits[..n] {
            [r, g, b] | [r, g, b, _] => Some([r / 15.0, g / 15.0, b / 15.0]),
            [r1, r2, g1, g2, b1, b2] | [r1, r2, g1, g2, b1, b2, _, _] => Some([
                (r1 * 16.0 + r2) / 255.0,
                (g1 * 16.0 + g2) / 255.0,
                (b1 * 16.0 + b2) / 255.0,
            ]),
            _ => None,
        };
    }
    if let Some(inner) = value
        .strip_prefix("rgba(")
        .or_else(|| value.strip_prefix("rgb("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let mut parts = [0.0f64; 3];
        if inner.contains(',') {
            if inner.contains('/') {
                return None;
            }
            let mut it = inner.split(',').map(str::trim);
            for slot in &mut parts {
                *slot = parse_finite_channel(it.next()?)?;
            }
            if let Some(alpha) = it.next() {
                parse_finite_channel(alpha)?;
            }
            if it.next().is_some() {
                return None;
            }
        } else {
            let mut slash = inner.split('/');
            let rgb_part = slash.next()?.trim();
            let alpha_part = slash.next().map(str::trim);
            if slash.next().is_some() {
                return None;
            }
            let mut it = rgb_part.split_ascii_whitespace();
            for slot in &mut parts {
                *slot = parse_finite_channel(it.next()?)?;
            }
            if it.next().is_some() {
                return None;
            }
            if let Some(alpha) = alpha_part {
                parse_finite_channel(alpha)?;
            }
        }
        let [r, g, b] = parts;
        return Some([r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)]);
    }
    let rgb = weavon_ast::match_name! { value.as_str(),
        "black" => [0u8, 0, 0],
        "white" => [255, 255, 255],
        "red" => [255, 0, 0],
        "green" => [0, 128, 0],
        "blue" => [0, 0, 255],
        "yellow" => [255, 255, 0],
        "orange" => [255, 165, 0],
        "purple" => [128, 0, 128],
        "gray" | "grey" => [128, 128, 128],
        "silver" => [192, 192, 192],
        "maroon" => [128, 0, 0],
        "navy" => [0, 0, 128],
        "teal" => [0, 128, 128],
        "olive" => [128, 128, 0],
        "lime" => [0, 255, 0],
        "aqua" | "cyan" => [0, 255, 255],
        "fuchsia" | "magenta" => [255, 0, 255],
        "pink" => [255, 192, 203],
        "brown" => [165, 42, 42],
        _ => return None,
    };
    Some([
        f64::from(rgb[0]) / 255.0,
        f64::from(rgb[1]) / 255.0,
        f64::from(rgb[2]) / 255.0,
    ])
}
