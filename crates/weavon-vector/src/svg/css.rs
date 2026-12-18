use std::sync::Arc;
use weavon_ast::slicing::SliceExt as _;

use super::Node;

/// CSS rule parsed from `<style>` blocks.
pub(super) struct CssRule {
    pub(super) selector: Selector,
    pub(super) decls: Arc<[(String, String)]>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Combinator {
    Descendant,
    Child,
}

enum SimpleSelector {
    Tag(String),
    Class(String),
    TagClass(String, String),
    Id(String),
}

impl SimpleSelector {
    fn specificity(&self) -> (u16, u16, u16) {
        match self {
            SimpleSelector::Tag(_) => (0, 0, 1),
            SimpleSelector::Class(_) => (0, 1, 0),
            SimpleSelector::TagClass(_, _) => (0, 1, 1),
            SimpleSelector::Id(_) => (1, 0, 0),
        }
    }

    fn matches(&self, node: &Node) -> bool {
        match self {
            SimpleSelector::Tag(t) => node.tag.eq_ignore_ascii_case(t),
            SimpleSelector::Class(c) => node
                .attr("class")
                .is_some_and(|classes| classes.split_ascii_whitespace().any(|tok| tok == c)),
            SimpleSelector::TagClass(t, c) => {
                node.tag.eq_ignore_ascii_case(t)
                    && node
                        .attr("class")
                        .is_some_and(|classes| classes.split_ascii_whitespace().any(|tok| tok == c))
            }
            SimpleSelector::Id(id) => node.attr("id").is_some_and(|nid| nid == id),
        }
    }
}

pub(super) struct Selector {
    /// Ordered from leftmost to rightmost; `parts[i].0` is the combinator
    /// connecting `parts[i - 1]` to `parts[i]`.
    parts: Vec<(Option<Combinator>, SimpleSelector)>,
}

impl Selector {
    pub(super) fn specificity(&self) -> (u16, u16, u16) {
        let mut ids = 0u16;
        let mut classes = 0u16;
        let mut tags = 0u16;
        for (_, part) in &self.parts {
            let (i, c, t) = part.specificity();
            ids = ids.saturating_add(i);
            classes = classes.saturating_add(c);
            tags = tags.saturating_add(t);
        }
        (ids, classes, tags)
    }

    pub(super) fn matches(&self, node: &Node, nodes: &[Node], ancestors: &[usize]) -> bool {
        let Some((last_comb, last_sel)) = self.parts.last() else {
            return false;
        };
        if !last_sel.matches(node) {
            return false;
        }
        if self.parts.len() == 1 {
            return true;
        }
        let mut anc_end = ancestors.len();
        let mut comb = *last_comb;
        for idx in (0..self.parts.len() - 1).rev() {
            let (prev_comb, sel) = &self.parts[idx];
            match comb {
                Some(Combinator::Child) => {
                    if anc_end == 0 {
                        return false;
                    }
                    anc_end -= 1;
                    let Some(anc) = nodes.get(ancestors.copy_at(anc_end)) else {
                        return false;
                    };
                    if !sel.matches(anc) {
                        return false;
                    }
                }
                Some(Combinator::Descendant) | None => {
                    let mut found = None;
                    for pos in (0..anc_end).rev() {
                        if let Some(anc) = nodes.get(ancestors.copy_at(pos))
                            && sel.matches(anc)
                        {
                            found = Some(pos);
                            break;
                        }
                    }
                    let Some(pos) = found else {
                        return false;
                    };
                    anc_end = pos;
                }
            }
            comb = *prev_comb;
        }
        true
    }
}

pub(super) fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some((before, after)) = rest.split_once("/*") {
        out.push_str(before);
        if let Some((_, tail)) = after.split_once("*/") {
            rest = tail;
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

pub(super) fn skip_css_at_rule(rest: &str) -> &str {
    let mut depth = 0usize;
    for (i, &b) in rest.as_bytes().iter().enumerate() {
        match b {
            b';' if depth == 0 => return rest.get(i + 1..).unwrap_or(""),
            b'{' => depth += 1,
            b'}' => {
                if depth <= 1 {
                    return rest.get(i + 1..).unwrap_or("");
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    ""
}

pub(super) fn parse_style_decls(input: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for decl in input.split(';') {
        let Some((k, v)) = decl.split_once(':') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        let val = val
            .strip_suffix("!important")
            .map_or(val, str::trim)
            .to_owned();
        if !key.is_empty() && !val.is_empty() {
            out.push((key, val));
        }
    }
    out
}

fn parse_atom_selector(raw: &str) -> Option<SimpleSelector> {
    let sel = raw.trim();
    if sel.is_empty()
        || sel
            .contains(|c: char| c.is_ascii_whitespace() || matches!(c, '>' | '+' | '~' | '[' | ':'))
    {
        return None;
    }
    if let Some(id) = sel.strip_prefix('#') {
        return (!id.is_empty()).then(|| SimpleSelector::Id(id.to_owned()));
    }
    if let Some(cls) = sel.strip_prefix('.') {
        return (!cls.is_empty()).then(|| SimpleSelector::Class(cls.to_owned()));
    }
    if let Some((tag, cls)) = sel.split_once('.') {
        if !tag.is_empty() && !cls.is_empty() && !cls.contains('.') {
            return Some(SimpleSelector::TagClass(tag.to_owned(), cls.to_owned()));
        }
        return None;
    }
    Some(SimpleSelector::Tag(sel.to_owned()))
}

pub(super) fn parse_simple_selector(raw: &str) -> Option<Selector> {
    let sel = raw.trim();
    if sel.is_empty() || sel.contains(['+', '~', '[', ':']) {
        return None;
    }
    let mut parts: Vec<(Option<Combinator>, SimpleSelector)> = Vec::new();
    let mut pending_comb: Option<Combinator> = None;
    let mut token = String::new();
    let flush = |token: &mut String,
                 pending_comb: &mut Option<Combinator>,
                 parts: &mut Vec<(Option<Combinator>, SimpleSelector)>|
     -> Option<()> {
        if token.is_empty() {
            return Some(());
        }
        let atom = parse_atom_selector(token)?;
        token.clear();
        let comb = if parts.is_empty() {
            None
        } else {
            Some(pending_comb.take().unwrap_or(Combinator::Descendant))
        };
        parts.push((comb, atom));
        Some(())
    };
    for ch in sel.chars() {
        if ch == '>' {
            flush(&mut token, &mut pending_comb, &mut parts)?;
            if parts.is_empty() || pending_comb == Some(Combinator::Child) {
                return None;
            }
            pending_comb = Some(Combinator::Child);
        } else if ch.is_ascii_whitespace() {
            flush(&mut token, &mut pending_comb, &mut parts)?;
            if !parts.is_empty() && pending_comb.is_none() {
                pending_comb = Some(Combinator::Descendant);
            }
        } else {
            token.push(ch);
        }
    }
    flush(&mut token, &mut pending_comb, &mut parts)?;
    if parts.is_empty() || pending_comb == Some(Combinator::Child) {
        return None;
    }
    Some(Selector { parts })
}
