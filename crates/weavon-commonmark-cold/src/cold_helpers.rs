//! Cold block-conversion and inline-extension helpers split out of `weavon-commonmark`.

use weavon_ast::{Attr, Block, Caption, Inline, MathType, Text};
use weavon_core::shared::emoji_from_alias;
use weavon_core::shared::text_from;

use crate::attrs;
use crate::marks::is_mark;

#[inline]
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || is_mark(c)
}

#[inline]
fn char_at(text: &str, pos: usize) -> Option<char> {
    text.get(pos..).and_then(|t| t.chars().next())
}

/// Turns a paragraph that holds only an image with a description into a figure.
pub fn make_figure(block: &mut Block) {
    let Block::Para(inlines) = block else {
        return;
    };
    let [Inline::Image(b)] = inlines.as_mut_slice() else {
        return;
    };
    let (attr, alt, target) = &mut **b;
    if alt.is_empty() {
        return;
    }
    let mut image_attr = std::mem::take(attr);
    let id = std::mem::take(&mut image_attr.id);
    let alt = std::mem::take(alt);
    let target = std::mem::take(target);
    *block = Block::figure(
        Attr::new(id, Vec::new(), Vec::new()),
        Caption {
            short: None,
            long: vec![Block::Plain(alt.clone())],
        },
        vec![Block::Plain(vec![Inline::image(image_attr, alt, target)])],
    );
}

/// Adds attributes to a block as `commonmark-pandoc` does. A block without
/// attributes goes into a div with the attribute `wrapper="1"`.
pub fn add_block_attrs(pairs: &attrs::Pairs, block: &mut Block) {
    match block {
        Block::Header(b) => {
            let (_, attr, _) = &mut **b;
            *attr = attrs::merge(pairs.clone(), std::mem::take(attr));
        }
        Block::CodeBlock(b) => {
            let (attr, _) = &mut **b;
            *attr = attrs::merge(pairs.clone(), std::mem::take(attr));
        }
        Block::Div(b) => {
            let (attr, _) = &mut **b;
            *attr = attrs::merge(pairs.clone(), std::mem::take(attr));
        }
        Block::Table(table) => {
            table.attr = attrs::merge(pairs.clone(), std::mem::take(&mut table.attr));
        }
        other => {
            let mut all = vec![("wrapper".to_owned(), "1".to_owned())];
            all.extend(pairs.iter().cloned());
            let inner = std::mem::replace(other, Block::HorizontalRule);
            *other = Block::div(attrs::merge(all, Attr::default()), vec![inner]);
        }
    }
}

/// Adds attributes to an inline as `commonmark-pandoc` does. An inline
/// without attributes goes into a span with the attribute `wrapper="1"`.
pub fn add_inline_attrs(pairs: &attrs::Pairs, inline: Inline) -> Inline {
    use crate::attrs::merge;
    match inline {
        Inline::Link(b) => {
            let (a, c, t) = *b;
            Inline::link(merge(pairs.clone(), a), c, t)
        }
        Inline::Image(b) => {
            let (a, c, t) = *b;
            Inline::image(merge(pairs.clone(), a), c, t)
        }
        Inline::Span(b) => {
            let (a, c) = *b;
            Inline::span(merge(pairs.clone(), a), c)
        }
        Inline::Code(b) => {
            let (a, t) = *b;
            Inline::code(merge(pairs.clone(), a), t)
        }
        other => {
            let mut all = vec![("wrapper".to_owned(), "1".to_owned())];
            all.extend(pairs.iter().cloned());
            Inline::span(merge(all, Attr::default()), vec![other])
        }
    }
}

pub fn raw_format(info: &str) -> Option<&str> {
    let inner = info.trim().strip_prefix('{')?.strip_suffix('}')?.trim();
    let format = inner.strip_prefix('=')?;
    (!format.is_empty() && format.chars().all(is_word_char)).then_some(format)
}

pub fn format_raw_text(text: &str) -> String {
    let mut out = text.to_owned();
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Removes the backticks of `tex_math_gfm` math: the same number of backticks at both ends.
pub fn strip_math_ticks(content: String) -> String {
    let lead = content.bytes().take_while(|&b| b == b'`').count();
    let trail = content.bytes().rev().take_while(|&b| b == b'`').count();
    if lead > 0 && lead == trail && content.len() > 2 * lead {
        content
            .get(lead..content.len() - lead)
            .map_or(content.clone(), str::to_owned)
    } else {
        content
    }
}

/// Changes `\\{` to `\{` and `\\}` to `\}` in `tex_math_gfm` inline math, as Pandoc does.
pub fn gfm_math_braces(content: &str) -> String {
    content.replace("\\\\{", "\\{").replace("\\\\}", "\\}")
}

/// Scans a `{=format}` raw attribute immediately following a code span.
pub fn scan_raw_attribute(text: &str, pos: usize) -> Option<(usize, Text)> {
    let s = text.as_bytes();
    if s.get(pos).copied().unwrap_or(0) != b'{' {
        return None;
    }
    let mut p = pos + 1;
    while matches!(s.get(p).copied().unwrap_or(0), b' ' | b'\t' | b'\n') {
        p += 1;
    }
    if s.get(p).copied().unwrap_or(0) != b'=' {
        return None;
    }
    p += 1;
    let start = p;
    while char_at(text, p).is_some_and(is_word_char) {
        p += char_at(text, p).map_or(1, char::len_utf8);
    }
    if p == start {
        return None;
    }
    let format = text_from(text.get(start..p).unwrap_or(""));
    while matches!(s.get(p).copied().unwrap_or(0), b' ' | b'\t' | b'\n') {
        p += 1;
    }
    (s.get(p).copied().unwrap_or(0) == b'}').then_some((p + 1, format))
}

/// Formats a smart-punctuation run of `n >= 2` hyphens into em/en dashes.
pub fn format_dashes(n: usize) -> String {
    let (em, en) = if n.is_multiple_of(3) {
        (n / 3, 0)
    } else if n.is_multiple_of(2) {
        (0, n / 2)
    } else if n % 3 == 2 {
        ((n - 2) / 3, 1)
    } else {
        ((n - 4) / 3, 2)
    };
    let mut text = "\u{2014}".repeat(em);
    text.push_str(&"\u{2013}".repeat(en));
    text
}

/// Scans `$...$` or `$$...$$` TeX math starting at `pos` (where `text[pos] == b'$'`).
pub fn scan_math_span(text: &str, pos: usize, math_gfm: bool) -> Option<(usize, MathType, Text)> {
    let s = text.as_bytes();
    let display = s.get(pos + 1).copied().unwrap_or(0) == b'$';
    let mut p = pos + if display { 2 } else { 1 };
    if !display && char_at(text, p).is_none_or(char::is_whitespace) {
        return None;
    }
    let content_start = p;
    let mut depth = 0usize;
    let mut steps = 0usize;
    let content_end;
    loop {
        steps += 1;
        if steps > 1000 && depth > 1000 {
            return None;
        }
        match s.get(p) {
            None => return None,
            Some(b'$') if depth == 0 => {
                if display {
                    if s.get(p + 1).copied().unwrap_or(0) == b'$' {
                        content_end = p;
                        p += 2;
                        break;
                    }
                    p += 1;
                } else {
                    content_end = p;
                    p += 1;
                    break;
                }
            }
            Some(b'\\') => p += 1 + char_at(text, p + 1).map_or(0, char::len_utf8),
            Some(b'%') => {
                while let Some(&b) = s.get(p) {
                    p += 1;
                    if b == b'\n' {
                        break;
                    }
                }
            }
            Some(b'{') => {
                depth += 1;
                if depth > 1000 {
                    return None;
                }
                p += 1;
            }
            Some(b'}') => {
                if depth == 0 {
                    return None;
                }
                depth -= 1;
                p += 1;
            }
            Some(_) => p += 1,
        }
    }
    let content = text.get(content_start..content_end).unwrap_or("");
    if display {
        return Some((p, MathType::DisplayMath, text_from(content)));
    }
    if content.is_empty()
        || content.ends_with([' ', '\t', '\n', '\r'])
        || char_at(text, p).is_some_and(|c| c.is_ascii_digit())
    {
        return None;
    }
    let content = if math_gfm {
        let cleaned = gfm_math_braces(&strip_math_ticks(content.to_owned()));
        text_from(&cleaned)
    } else {
        text_from(content)
    };
    Some((p, MathType::InlineMath, content))
}

/// Scans an `:emoji:` shortcode starting at `pos` (where `text[pos] == b':'`).
pub fn scan_emoji_at(text: &str, pos: usize) -> Option<(usize, &str, &'static str)> {
    let s = text.as_bytes();
    let start = pos + 1;
    let mut p = start;
    while let Some(c) = char_at(text, p) {
        crate::steps::add(1);
        if is_word_char(c) || matches!(c, '_' | '+' | '-') {
            p += c.len_utf8();
        } else {
            break;
        }
    }
    if p == start || s.get(p).copied().unwrap_or(0) != b':' {
        return None;
    }
    let alias = text.get(start..p).unwrap_or("");
    let emoji = emoji_from_alias(alias)?;
    Some((p + 1, alias, emoji))
}

/// For each byte position, the end of the run of characters that can be in a
/// domain part, and in the local part of an email address.
pub struct Runs {
    pub domain_end: Vec<usize>,
    pub email_end: Vec<usize>,
}

impl Runs {
    pub fn new(text: &str) -> Self {
        let mut domain_end: Vec<usize> = (0..=text.len()).collect();
        let mut email_end = domain_end.clone();
        for (index, c) in text.char_indices().rev() {
            crate::steps::add(1);
            let next = index + c.len_utf8();
            let word = is_word_char(c);
            if word || c == '-' || c == '_' {
                let end = domain_end.get(next).copied().unwrap_or(next);
                if let Some(slot) = domain_end.get_mut(index) {
                    *slot = end;
                }
            }
            if word || matches!(c, '.' | '-' | '_' | '+') {
                let end = email_end.get(next).copied().unwrap_or(next);
                if let Some(slot) = email_end.get_mut(index) {
                    *slot = end;
                }
            }
        }
        Runs {
            domain_end,
            email_end,
        }
    }
}
