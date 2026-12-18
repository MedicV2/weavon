use super::*;

/// Parses a block-element / class / id / simple descendant selector.
pub(super) fn parse_box_selector(selector: &str) -> Option<BoxSelector> {
    let s = selector.trim();
    if s.is_empty() || s.contains(':') || s.contains('[') || s.contains('@') {
        return None;
    }
    // Split on combinators (`>` or whitespace), keeping at most 2 compound parts.
    let parts: Vec<&str> = s
        .split(|c: char| c.is_ascii_whitespace() || c == '>')
        .filter(|part| !part.is_empty())
        .collect();
    let (ancestor_class, target) = match parts.as_slice() {
        [single] => (None, *single),
        [anc, target] => {
            let anc_cls = parse_simple_class_only(anc)?;
            (Some(anc_cls), *target)
        }
        _ => return None,
    };
    let (tag, class, id) = parse_compound_selector(target)?;
    if tag.is_none() && class.is_none() && id.is_none() {
        return None;
    }
    Some(BoxSelector {
        ancestor_class,
        tag,
        class,
        id,
    })
}

pub(super) fn parse_simple_class_only(compound: &str) -> Option<String> {
    let (_, class, _) = parse_compound_selector(compound)?;
    class
}

pub(super) fn parse_compound_selector(
    compound: &str,
) -> Option<(Option<String>, Option<String>, Option<String>)> {
    let mut tag = None;
    let mut class = None;
    let mut id = None;
    let mut rest = compound.trim();
    if rest.is_empty() {
        return None;
    }
    if !rest.starts_with('.') && !rest.starts_with('#') {
        let end = rest.find(['.', '#']).unwrap_or(rest.len());
        let t = str_to(rest, end);
        if !is_css_ident(t) {
            return None;
        }
        tag = Some(t.to_ascii_lowercase());
        rest = str_from(rest, end);
    }
    while let Some(&kind) = rest.as_bytes().first() {
        let after = str_from(rest, 1);
        let end = after.find(['.', '#']).unwrap_or(after.len());
        let name = str_to(after, end);
        if !is_css_ident(name) {
            return None;
        }
        match kind {
            b'.' => {
                if class.is_some() {
                    return None;
                }
                class = Some(name.to_owned());
            }
            b'#' => {
                if id.is_some() {
                    return None;
                }
                id = Some(name.to_owned());
            }
            _ => return None,
        }
        rest = str_from(after, end);
    }
    Some((tag, class, id))
}

/// Parses link pseudo-element selectors like:
/// `a::after`, `a.toc-link::after`, `.toc a::after`, `a[href^="#"]::after`,
/// `.toc a[href^="#"]::after`, `#toc a::after`, `.toc-link::after`.
pub(super) fn parse_link_pseudo_selector(selector: &str) -> Option<LinkPseudoTarget> {
    let s = selector.trim();
    let (head, pos) = if let Some(h) = s
        .strip_suffix("::after")
        .or_else(|| s.strip_suffix(":after"))
    {
        (h.trim(), LinkPseudoPos::After)
    } else {
        let h = s
            .strip_suffix("::before")
            .or_else(|| s.strip_suffix(":before"))?;
        (h.trim(), LinkPseudoPos::Before)
    };
    if head.is_empty() {
        return None;
    }
    let parts: Vec<&str> = head
        .split(|c: char| c.is_ascii_whitespace() || c == '>')
        .filter(|part| !part.is_empty())
        .collect();
    let (ancestor, target) = match parts.as_slice() {
        [single] => (None, *single),
        [anc, target] => (Some(*anc), *target),
        _ => return None,
    };
    let mut ancestor_class = None;
    let mut ancestor_id = None;
    if let Some(anc) = ancestor {
        let (_, cls, id) = parse_compound_selector(anc)?;
        if cls.is_none() && id.is_none() {
            return None;
        }
        ancestor_class = cls;
        ancestor_id = id;
    }
    // Check optional `[href^="#"]` or `[href^='#']` attribute matcher on target.
    let (target_base, internal_only) = if let Some((before, attr_part)) = target.split_once('[') {
        let inside = attr_part.strip_suffix(']')?.trim();
        let compact: String = inside.chars().filter(|c| !c.is_whitespace()).collect();
        let internal = compact.eq_ignore_ascii_case("href^=\"#\"")
            || compact.eq_ignore_ascii_case("href^='#'")
            || compact.eq_ignore_ascii_case("href^=#");
        if !internal {
            return None;
        }
        (before, true)
    } else {
        (target, false)
    };
    let (tag, link_class, link_id) = parse_compound_selector(target_base)?;
    if link_id.is_some() {
        return None;
    }
    if let Some(t) = &tag
        && !t.eq_ignore_ascii_case("a")
    {
        return None;
    }
    // Either explicitly targets `a` or targets a class (e.g. `.toc-link::after`).
    if tag.is_none() && link_class.is_none() {
        return None;
    }
    Some(LinkPseudoTarget {
        pos,
        ancestor_class,
        ancestor_id,
        link_class,
        internal_only,
    })
}

pub(super) struct LinkPseudoBody {
    pub(super) content: Vec<ContentItem>,
    pub(super) color: Option<Rgb>,
    pub(super) bold: Option<bool>,
    pub(super) italic: Option<bool>,
    pub(super) font_size: Option<Size>,
}

pub(super) fn parse_link_pseudo_body(decls: &[(String, String)]) -> Option<LinkPseudoBody> {
    let mut content: Option<Vec<ContentItem>> = None;
    let mut color = None;
    let mut bold = None;
    let mut italic = None;
    let mut font_size = None;
    for (name, value) in decls {
        let lower = value.to_ascii_lowercase();
        weavon_ast::match_name! { name.as_str(),
            "content" => {
                if let Some(Some(items)) = parse_content(value) {
                    content = Some(items);
                }
            },
            "color" => color = parse_color(value).or(color),
            "font-weight" => {
                bold = Some(
                    matches!(lower.as_str(), "bold" | "bolder")
                        || lower.parse::<u32>().is_ok_and(|w| w >= 600),
                );
            },
            "font-style" => italic = Some(lower == "italic" || lower == "oblique"),
            "font-size" => font_size = size(value).or(font_size),
            _ => {}
        }
    }
    let content = content.filter(|items| !items.is_empty())?;
    Some(LinkPseudoBody {
        content,
        color,
        bold,
        italic,
        font_size,
    })
}
