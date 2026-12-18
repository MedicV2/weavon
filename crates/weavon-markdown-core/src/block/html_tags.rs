//! Pure HTML tag-name and comment classifiers used by the hot tokenizer and
//! block parser. Full HTML container / closer scanning lives in cold
//! `weavon-markdown`.

use weavon_ast::Text;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

/// Block-level HTML tag names, grouped by role.
pub const BLOCK_TAGS: &[&str] = &[
    // Document and metadata
    "html",
    "head",
    "title",
    "meta",
    "body",
    "script",
    "noscript",
    "style",
    // Sectioning and grouping
    "main",
    "header",
    "footer",
    "nav",
    "section",
    "article",
    "aside",
    "address",
    "hgroup",
    "div",
    "p",
    "pre",
    "hr",
    "blockquote",
    "figure",
    "figcaption",
    "details",
    "summary",
    "ins",
    "del",
    // Headings
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    // Lists
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "menu",
    // Tables
    "table",
    "caption",
    "colgroup",
    "col",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "th",
    "td",
    // Forms and interactive elements
    "form",
    "fieldset",
    "button",
    "textarea",
    "output",
    "progress",
    // Embedded content and media
    "iframe",
    "embed",
    "object",
    "audio",
    "video",
    "source",
    "track",
    "canvas",
    "svg",
    "map",
    "area",
    // Legacy HTML4 block elements
    "applet",
    "center",
    "dir",
    "frameset",
    "isindex",
    "noframes",
    // DocBook block elements recognized by Pandoc's Markdown reader
    "bibliolist",
    "calloutlist",
    "caution",
    "classsynopsis",
    "cmdsynopsis",
    "epigraph",
    "equation",
    "example",
    "formalpara",
    "funcsynopsis",
    "glosslist",
    "important",
    "informalequation",
    "informalexample",
    "informalfigure",
    "informaltable",
    "itemizedlist",
    "literallayout",
    "mediaobject",
    "msgset",
    "note",
    "orderedlist",
    "para",
    "procedure",
    "programlisting",
    "programlistingco",
    "qandaset",
    "screen",
    "screenco",
    "screenshot",
    "segmentedlist",
    "sidebar",
    "simpara",
    "simplelist",
    "synopsis",
    "task",
    "tip",
    "variablelist",
    "warning",
];

/// The LaTeX environments that a paragraph reads as raw TeX inlines, not as
/// a raw block.
pub const MATH_ENVIRONMENTS: &[&str] = &[
    "align",
    "alignat",
    "displaymath",
    "eqnarray",
    "equation",
    "flalign",
    "gather",
    "math",
    "multline",
];

/// Block tags that do not end a paragraph after text on the same line.
pub const MID_LINE_INLINE_TAGS: &[&str] = &[
    "embed", "iframe", "map", "noscript", "object", "progress", "source", "style", "track", "video",
];

/// The block tags of elements that have no content and no closing tag.
pub const VOID_TAGS: &[&str] = &["area", "col", "embed", "hr", "meta", "source", "track"];

/// Whether the start tag `tag` of the element `name` holds no content: the
/// element is void or the tag closes itself.
#[inline]
pub fn holds_nothing(name: &str, tag: &str) -> bool {
    VOID_TAGS.contains(&name) || tag.ends_with("/>")
}

/// Block tags that start a raw block but do not end a paragraph.
pub const NON_INTERRUPTING_TAGS: &[&str] =
    &["applet", "area", "audio", "button", "del", "ins", "svg"];

/// Returns the name and the closing flag of an HTML tag at the start of `s`.
#[inline]
pub fn html_tag_name(s: &str) -> Option<(Text, bool)> {
    if !s.starts_with('<') {
        return None;
    }
    html_tag_name_inner(s)
}

fn html_tag_name_inner(s: &str) -> Option<(Text, bool)> {
    let t = s.strip_prefix('<')?;
    let (closing, t) = match t.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, t),
    };
    let bytes = t.as_bytes();
    let &first = bytes.first()?;
    let len = if first.is_ascii() {
        if !first.is_ascii_alphabetic() {
            return None;
        }
        let mut i = 1;
        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b':' | b'_') {
                i += 1;
            } else if b >= 0x80 {
                // Non-ASCII continuation; fall back to char iteration.
                let extra: usize = t[i..]
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '-' || *c == ':' || *c == '_')
                    .map(char::len_utf8)
                    .sum();
                i += extra;
                break;
            } else {
                break;
            }
        }
        i
    } else {
        let mut chars = t.chars();
        let c0 = chars.next()?;
        if !c0.is_alphabetic() {
            return None;
        }
        c0.len_utf8()
            + chars
                .take_while(|c| c.is_alphanumeric() || *c == '-' || *c == ':' || *c == '_')
                .map(char::len_utf8)
                .sum::<usize>()
    };
    if len == 0 || bytes.copy_at(len - 1) == b':' {
        return None;
    }
    match bytes.get(len) {
        None | Some(b' ' | b'>' | b'/' | b'\n') => {
            let raw = t.at(..len);
            let lower = if raw.bytes().all(|b| !b.is_ascii_uppercase()) {
                text_from(raw)
            } else {
                text_from(raw).to_ascii_lowercase()
            };
            Some((lower, closing))
        }
        _ => None,
    }
}

/// Zero-allocation ASCII tag name extraction for block-tag checks.
/// All HTML and DocBook block tag names are pure ASCII of length <= 16.
#[inline]
fn ascii_tag_name_lower<'a>(s: &str, buf: &'a mut [u8; 24]) -> Option<(&'a str, bool)> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'<') {
        return None;
    }
    let (closing, start) = if bytes.get(1) == Some(&b'/') {
        (true, 2)
    } else {
        (false, 1)
    };
    let &first = bytes.get(start)?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    buf[0] = first.to_ascii_lowercase();
    let mut len = 1usize;
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b':' | b'_') {
            if len >= buf.len() {
                return None;
            }
            buf[len] = b.to_ascii_lowercase();
            len += 1;
            i += 1;
        } else {
            break;
        }
    }
    if buf.copy_at(len - 1) == b':' {
        return None;
    }
    match bytes.get(i) {
        None | Some(b' ' | b'>' | b'/' | b'\n') => {
            std::str::from_utf8(&buf[..len]).ok().map(|n| (n, closing))
        }
        _ => None,
    }
}

/// Tells whether `s` starts a comment (`<!--` not followed by `>` or `->`)
/// or a processing instruction (`<?` and an ASCII letter).
pub fn starts_comment_or_pi(s: &str) -> bool {
    match s.strip_prefix("<!--") {
        Some(rest) => !rest.starts_with('>') && !rest.starts_with("->"),
        None => s
            .strip_prefix("<?")
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_alphabetic())),
    }
}

/// Returns the byte length of a comment, which ends at `-->`, or of a
/// processing instruction, which ends at the first `>`.
pub fn html_comment_or_pi_len(s: &str) -> Option<usize> {
    if !starts_comment_or_pi(s) {
        return None;
    }
    if s.starts_with("<!--") {
        s.get(4..)?.find("-->").map(|i| i + 7)
    } else {
        s.find('>').map(|i| i + 1)
    }
}

/// Tells whether `s` starts with the name of a block tag that ends a paragraph.
pub fn is_block_tag_name(s: &str) -> bool {
    let mut buf = [0u8; 24];
    ascii_tag_name_lower(s, &mut buf).is_some_and(|(name, _)| {
        weavon_ast::is_name!(name, in BLOCK_TAGS) && !NON_INTERRUPTING_TAGS.contains(&name)
    })
}

/// Tells whether `s` starts with the name of a block tag that ends a
/// paragraph after text on the same line.
pub fn is_mid_line_block_tag_name(s: &str) -> bool {
    let mut buf = [0u8; 24];
    ascii_tag_name_lower(s, &mut buf).is_some_and(|(name, closing)| {
        weavon_ast::is_name!(name, in BLOCK_TAGS)
            && !NON_INTERRUPTING_TAGS.contains(&name)
            && !MID_LINE_INLINE_TAGS.contains(&name)
            && !(closing && name == "script")
    })
}
