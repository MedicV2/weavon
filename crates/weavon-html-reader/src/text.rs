//! Helpers below the tree rules: the inline list with the join rules of
//! `pandoc-types`, the conversion of a text token to inlines, attributes and URLs.

use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Inline, QuoteType, Text};
use weavon_core::{Extension, Extensions};
pub(crate) use weavon_html_reader_cold::special::{TextMode, read_integer, style_property};
use weavon_tagsoup::BorrowedAttr;

/// A list of inlines that joins neighbours as the `Inlines` monoid of
/// `pandoc-types` 1.23.1 does (`Text.Pandoc.Builder`, BSD-3-Clause).
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Inlines(pub(crate) Vec<Inline>);

impl Inlines {
    #[inline]
    pub(crate) fn new() -> Self {
        Inlines(Vec::new())
    }

    /// Moves the items out directly without copying.
    #[inline]
    pub(crate) fn into_exact(self) -> Vec<Inline> {
        self.0
    }

    /// Drains the items into an exact-capacity vector, leaving `self.0` empty
    /// with its capacity intact for reuse in a scratch pool.
    #[inline]
    pub(crate) fn drain_exact(&mut self) -> Vec<Inline> {
        if self.0.is_empty() {
            return Vec::new();
        }
        let mut exact = Vec::with_capacity(self.0.len());
        exact.append(&mut self.0);
        exact
    }

    /// Trims leading and trailing spaces/soft breaks and drains the remaining
    /// items into an exact-capacity vector, leaving `self.0` empty with its
    /// capacity intact for reuse in a scratch pool.
    #[inline]
    pub(crate) fn drain_trimmed_exact(&mut self) -> Vec<Inline> {
        weavon_core::shared::drain_trimmed_exact(&mut self.0)
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Appends one inline and joins it with the last one where the monoid does.
    pub(crate) fn push(&mut self, inline: Inline) {
        let Some(last) = self.0.last_mut() else {
            self.0.push(inline);
            return;
        };
        match (last, inline) {
            (Inline::Space, Inline::Space)
            | (Inline::SoftBreak, Inline::Space | Inline::SoftBreak)
            | (Inline::LineBreak, Inline::Space | Inline::SoftBreak) => {}
            (last @ Inline::Space, Inline::SoftBreak) => *last = Inline::SoftBreak,
            (last @ (Inline::Space | Inline::SoftBreak), Inline::LineBreak) => {
                *last = Inline::LineBreak;
            }
            (Inline::Str(a), Inline::Str(b)) => a.push_str(&b),
            (Inline::Emph(a), Inline::Emph(b))
            | (Inline::Underline(a), Inline::Underline(b))
            | (Inline::Strong(a), Inline::Strong(b))
            | (Inline::Subscript(a), Inline::Subscript(b))
            | (Inline::Superscript(a), Inline::Superscript(b))
            | (Inline::Strikeout(a), Inline::Strikeout(b)) => a.extend(b),
            (_, inline) => self.0.push(inline),
        }
    }

    /// Appends a list, draining `other` in place so its buffer can be reused.
    /// Only the two inlines at the border can join.
    #[inline]
    pub(crate) fn append_from(&mut self, other: &mut Inlines) {
        let mut rest = other.0.drain(..);
        if let Some(first) = rest.next() {
            self.push(first);
            self.0.extend(rest);
        }
    }

    /// Moves the space at each end out of an element and appends directly to
    /// `out`, as Pandoc does for emphasis and links: `<b> x </b>` is a space,
    /// `Strong [x]` and a space. Leaves `self.0` empty with capacity intact.
    #[inline]
    pub(crate) fn push_wrapped_from(
        &mut self,
        out: &mut Inlines,
        wrap: impl FnOnce(Vec<Inline>) -> Inline,
    ) {
        let edge = |inline: Option<&Inline>| match inline {
            Some(Inline::Space) => Some(Inline::Space),
            Some(Inline::SoftBreak) => Some(Inline::SoftBreak),
            _ => None,
        };
        let left = edge(self.0.first());
        let right = edge(self.0.last());
        if let Some(left) = left {
            out.push(left);
        }
        out.push(wrap(self.drain_trimmed_exact()));
        if let Some(right) = right {
            out.push(right);
        }
    }

    /// Moves the space at each end out of an element, as Pandoc does for
    /// emphasis and links: `<b> x </b>` is a space, `Strong [x]` and a space.
    #[cfg(test)]
    pub(crate) fn wrap_extracting_spaces(
        mut self,
        wrap: impl FnOnce(Vec<Inline>) -> Inline,
    ) -> Self {
        let mut out = Inlines::new();
        self.push_wrapped_from(&mut out, wrap);
        out
    }
}

/// Returns true when the text has only white space.
#[inline]
pub(crate) fn is_blank(text: &str) -> bool {
    text.bytes()
        .all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
}

/// How a text token becomes inlines.
/// Converts a text token to inlines.
pub(crate) fn text_inlines(text: &str, mode: TextMode, extensions: Extensions, out: &mut Inlines) {
    quoted_text_inlines(text, mode, extensions, None, out);
}

/// Converts a text token inside a quotation of the kind `context`. A
/// quotation mark of that kind does not open a quotation there.
pub(crate) fn quoted_text_inlines(
    text: &str,
    mode: TextMode,
    extensions: Extensions,
    context: Option<QuoteType>,
    out: &mut Inlines,
) {
    if mode != TextMode::Pre && plain_words(text, mode, extensions, out) == PlainWords::Converted {
        return;
    }
    weavon_html_reader_cold::special::convert_text_cold(
        text, mode, extensions, context, &mut out.0,
    );
}
/// The bytes that can make a text special for `plain_words`.
const MAYBE_SPECIAL: [bool; 256] = {
    let mut table = [false; 256];
    let bytes = *b"$\\-.'\"";
    let mut i = 0;
    while i < bytes.len() {
        table[bytes[i] as usize] = true;
        i += 1;
    }
    table[0xC2] = true;
    table
};

#[inline(always)]
fn is_space_byte(b: u8) -> bool {
    const MASK: u64 = (1u64 << b' ') | (1u64 << b'\t') | (1u64 << b'\n') | (1u64 << b'\r');
    b <= b' ' && ((1u64 << b) & MASK) != 0
}

/// Single-pass direct splitter for standalone `<tag>text</tag>` elements when
/// `mode != TextMode::Pre` and no special text extensions (`Smart`, TeX math,
/// `RawTex`) are enabled.
///
/// Returns `Some((leading_edge, trimmed_inlines, trailing_edge))` allocated
/// directly into an exact-sized `Vec<Inline>` (zero scratch-pool bounce and
/// zero `drain_trimmed_exact` element copy), or `None` when the full
/// `quoted_text_inlines` path is required.
pub(crate) fn plain_words_trimmed_edges(
    text: &str,
    mode: TextMode,
    extensions: Extensions,
) -> Option<(Option<Inline>, Vec<Inline>, Option<Inline>)> {
    if mode == TextMode::Pre
        || extensions.contains(Extension::Smart)
        || extensions.contains(Extension::TexMathDollars)
        || extensions.contains(Extension::TexMathSingleBackslash)
        || extensions.contains(Extension::TexMathDoubleBackslash)
        || extensions.contains(Extension::RawTex)
    {
        return None;
    }
    let bytes = text.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return Some((None, Vec::new(), None));
    }
    if has_special_byte(bytes, false, false, false, mode != TextMode::Attribute) {
        return None;
    }
    let mut lo = 0usize;
    let mut left_nl = false;
    while lo < len && is_space_byte(bytes[lo]) {
        left_nl |= matches!(bytes[lo], b'\n' | b'\r');
        lo += 1;
    }
    let left_edge = (lo > 0).then_some(if left_nl {
        Inline::SoftBreak
    } else {
        Inline::Space
    });
    if lo == len {
        return Some((left_edge.clone(), Vec::new(), left_edge));
    }
    let mut hi = len;
    let mut right_nl = false;
    while hi > lo && is_space_byte(bytes.copy_at(hi - 1)) {
        right_nl |= matches!(bytes[hi - 1], b'\n' | b'\r');
        hi -= 1;
    }
    let right_edge = (hi < len).then_some(if right_nl {
        Inline::SoftBreak
    } else {
        Inline::Space
    });
    let trimmed = text.at(lo..hi);
    let tb = trimmed.as_bytes();
    let tlen = tb.len();
    // Scan first word directly without pre-scanning for whitespace count.
    let mut i = 0usize;
    while i < tlen && !is_space_byte(tb[i]) {
        i += 1;
    }
    let first_word = Inline::Str(weavon_core::shared::text_from(trimmed.at(..i)));
    if i == tlen {
        return Some((left_edge, vec![first_word], right_edge));
    }
    let cap = if tlen <= 24 {
        tlen.max(4)
    } else {
        tlen / 2 + 4
    };
    let mut out = Vec::with_capacity(cap);
    out.push(first_word);
    // Emit separator after first word, then loop over remaining words.
    loop {
        let sep = tb.copy_at(i);
        if (sep == b' ' || sep == b'\n') && i + 1 < tlen && (tb[i + 1] as i8) > 0x20 {
            out.push(if sep == b'\n' {
                Inline::SoftBreak
            } else {
                Inline::Space
            });
            i += 1;
        } else {
            let mut has_nl = matches!(sep, b'\n' | b'\r');
            i += 1;
            while i < tlen && is_space_byte(tb[i]) {
                has_nl |= matches!(tb[i], b'\n' | b'\r');
                i += 1;
            }
            out.push(if has_nl {
                Inline::SoftBreak
            } else {
                Inline::Space
            });
            if i >= tlen {
                break;
            }
        }
        let start = i;
        while i < tlen && !is_space_byte(tb[i]) {
            i += 1;
        }
        out.push(Inline::Str(weavon_core::shared::text_from(
            trimmed.at(start..i),
        )));
        if i >= tlen {
            break;
        }
    }
    Some((left_edge, out, right_edge))
}

/// Converts a text with no special character and no character that
/// `legacy_character` changes, as `convert` does, without a character list.
/// Returns `PlainWords::Special` and appends nothing for another text.
fn plain_words(
    text: &str,
    mode: TextMode,
    extensions: Extensions,
    out: &mut Inlines,
) -> PlainWords {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return PlainWords::Converted;
    }
    let dollars = extensions.contains(Extension::TexMathDollars);
    let backslash = extensions.contains(Extension::TexMathSingleBackslash)
        || extensions.contains(Extension::TexMathDoubleBackslash)
        || extensions.contains(Extension::RawTex);
    let smart = extensions.contains(Extension::Smart);
    let legacy = mode != TextMode::Attribute;
    if has_special_byte(bytes, dollars, backslash, smart, legacy) {
        return PlainWords::Special;
    }
    split_words(text, out);
    PlainWords::Converted
}

#[derive(PartialEq, Eq)]
enum PlainWords {
    Converted,
    Special,
}

#[inline(always)]
fn has_special_byte(
    bytes: &[u8],
    dollars: bool,
    backslash: bool,
    smart: bool,
    legacy: bool,
) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if MAYBE_SPECIAL[usize::from(b)] {
            let is_special = match b {
                b'$' => dollars,
                b'\\' => backslash,
                b'-' => smart && bytes.get(i + 1) == Some(&b'-'),
                b'.' => smart && bytes.get(i + 1) == Some(&b'.') && bytes.get(i + 2) == Some(&b'.'),
                b'\'' | b'"' => smart,
                0xC2 => {
                    legacy
                        && bytes
                            .get(i + 1)
                            .is_some_and(|next| (0x80..=0x9F).contains(next))
                }
                _ => false,
            };
            if is_special {
                return true;
            }
        }
        i += 1;
    }
    false
}

#[inline(always)]
fn split_words(text: &str, out: &mut Inlines) {
    let bytes = text.as_bytes();
    // The white space characters are ASCII, so each run ends at a character boundary.
    // Only the first piece can join the previous inline in `out`; all following
    // pieces alternate between words and whitespace runs and never merge.
    let len = bytes.len();
    let mut i = 0;
    if !out.0.is_empty() {
        let b = bytes[0];
        let first = if is_space_byte(b) {
            let mut has_nl = matches!(b, b'\n' | b'\r');
            i = 1;
            while i < len {
                let c = bytes[i];
                if !is_space_byte(c) {
                    break;
                }
                has_nl |= matches!(c, b'\n' | b'\r');
                i += 1;
            }
            if has_nl {
                Inline::SoftBreak
            } else {
                Inline::Space
            }
        } else {
            i = 1;
            while i < len && !is_space_byte(bytes[i]) {
                i += 1;
            }
            Inline::Str(weavon_ast::Text::new(&text[..i]))
        };
        out.push(first);
    }
    while i < len {
        let b = bytes[i];
        if is_space_byte(b) {
            let mut has_nl = matches!(b, b'\n' | b'\r');
            i += 1;
            while i < len {
                let c = bytes[i];
                if !is_space_byte(c) {
                    break;
                }
                has_nl |= matches!(c, b'\n' | b'\r');
                i += 1;
            }
            out.0.push(if has_nl {
                Inline::SoftBreak
            } else {
                Inline::Space
            });
        } else {
            let start = i;
            i += 1;
            while i < len && !is_space_byte(bytes[i]) {
                i += 1;
            }
            out.0
                .push(Inline::Str(weavon_ast::Text::new(text.at(start..i))));
        }
    }
}

/// The attribute names of HTML that keep a `data-` prefix: Pandoc removes the
/// prefix from each other name. The list is sorted. Found with the oracle.
#[rustfmt::skip]
const HTML_ATTRIBUTES: &[&str] = &[
    "abbr", "accept", "accept-charset", "accesskey", "action", "align", "alink", "allow",
    "allowfullscreen", "alt", "archive", "as", "async", "autocapitalize", "autocomplete",
    "autofocus", "autoplay", "axis", "background", "bgcolor", "border", "cellpadding",
    "cellspacing", "char", "charoff", "charset", "checked", "cite", "class", "classid", "clear",
    "code", "codebase", "codetype", "color", "cols", "colspan", "compact", "content",
    "contenteditable", "controls", "coords", "crossorigin", "data", "datetime", "declare",
    "decoding", "default", "defer", "dir", "dirname", "disabled", "download", "draggable",
    "enctype", "enterkeyhint", "face", "for", "form", "formaction", "formenctype", "formmethod",
    "formnovalidate", "formtarget", "frame", "frameborder", "headers", "height", "hidden", "high",
    "href", "hreflang", "hspace", "http-equiv", "id", "inputmode", "integrity", "is", "ismap",
    "itemid", "itemprop", "itemref", "itemscope", "itemtype", "kind", "label", "lang", "language",
    "link", "list", "loading", "longdesc", "loop", "low", "manifest", "marginheight",
    "marginwidth", "max", "maxlength", "media", "method", "min", "minlength", "multiple", "muted",
    "name", "nohref", "nomodule", "nonce", "noresize", "noshade", "novalidate", "nowrap", "object",
    "onabort", "onblur", "onchange", "onclick", "ondblclick", "onerror", "onfocus", "onkeydown",
    "onkeypress", "onkeyup", "onload", "onmousedown", "onmousemove", "onmouseout", "onmouseover",
    "onmouseup", "onreset", "onselect", "onsubmit", "onunload", "open", "optimum", "pattern",
    "ping", "placeholder", "playsinline", "poster", "preload", "profile", "prompt", "readonly",
    "referrerpolicy", "rel", "required", "rev", "reversed", "role", "rows", "rowspan", "rules",
    "sandbox", "scheme", "scope", "scrolling", "selected", "shape", "size", "sizes", "slot",
    "span", "spellcheck", "src", "srcdoc", "srclang", "srcset", "standby", "start", "step",
    "style", "summary", "tabindex", "target", "text", "title", "translate", "type",
    "typemustmatch", "usemap", "valign", "value", "valuetype", "version", "vlink", "vspace",
    "width", "wrap",
];

/// Cleaned attribute `(name, value)` pairs borrowed from the token stream.
///
/// Up to four attributes live inline on the stack with zero heap allocations.
pub(crate) enum CleanAttrs<'a> {
    Inline {
        items: [(&'a str, &'a str); 4],
        len: usize,
    },
    Heap(Vec<(&'a str, &'a str)>),
}

impl<'a> CleanAttrs<'a> {
    #[inline]
    pub(crate) fn new() -> Self {
        Self::Inline {
            items: [("", ""); 4],
            len: 0,
        }
    }

    #[inline]
    pub(crate) fn as_slice(&self) -> &[(&'a str, &'a str)] {
        match self {
            Self::Inline { items, len } => items.get(..*len).unwrap_or_default(),
            Self::Heap(vec) => vec.as_slice(),
        }
    }

    #[inline]
    fn push(&mut self, item: (&'a str, &'a str)) {
        match self {
            Self::Inline { items, len } => {
                if let Some(slot) = items.get_mut(*len) {
                    *slot = item;
                    *len += 1;
                } else {
                    let mut vec = Vec::with_capacity(8);
                    vec.extend_from_slice(items.at(..*len));
                    vec.push(item);
                    *self = Self::Heap(vec);
                }
            }
            Self::Heap(vec) => vec.push(item),
        }
    }
}

impl<'a> std::ops::Deref for CleanAttrs<'a> {
    type Target = [(&'a str, &'a str)];

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

#[inline]
fn clean_attr_key(key: &str) -> &str {
    match key.strip_prefix("data-") {
        Some(rest) if !weavon_ast::is_name!(rest, in HTML_ATTRIBUTES) => rest,
        _ if key == "xml:lang" => "lang",
        _ => key,
    }
}

/// Maps the attribute names as Pandoc does and keeps the first of each name.
#[inline]
#[cfg(test)]
pub(crate) fn clean_attributes<'a>(raw: &'a [BorrowedAttr<'a>]) -> CleanAttrs<'a> {
    match raw {
        [] => CleanAttrs::new(),
        [(k, v)] => CleanAttrs::Inline {
            items: [
                (clean_attr_key(k.as_ref()), v.as_ref()),
                ("", ""),
                ("", ""),
                ("", ""),
            ],
            len: 1,
        },
        _ => clean_attributes_iter(raw.iter().map(|(k, v)| (k.as_ref(), v.as_ref()))),
    }
}

/// Maps compact attribute names as Pandoc does and keeps the first of each name.
#[inline]
pub(crate) fn clean_compact_attributes<'a>(
    input: &'a str,
    tokens: &'a weavon_tagsoup::CompactTokens,
    raw: &[weavon_tagsoup::CompactAttr],
) -> CleanAttrs<'a> {
    match raw {
        [] => CleanAttrs::new(),
        [a] => CleanAttrs::Inline {
            items: [
                (
                    clean_attr_key(tokens.resolve(input, a.key)),
                    tokens.resolve(input, a.value),
                ),
                ("", ""),
                ("", ""),
                ("", ""),
            ],
            len: 1,
        },
        _ => clean_attributes_iter(
            raw.iter()
                .map(|a| (tokens.resolve(input, a.key), tokens.resolve(input, a.value))),
        ),
    }
}

/// Maps attribute names from an iterator as Pandoc does and keeps the first of each name.
pub(crate) fn clean_attributes_iter<'a>(
    raw: impl Iterator<Item = (&'a str, &'a str)>,
) -> CleanAttrs<'a> {
    let mut out = CleanAttrs::new();
    let mut seen: Option<std::collections::HashSet<&'a str>> = None;
    for (key, value) in raw {
        let name = clean_attr_key(key);
        let is_new = match &mut seen {
            Some(set) => set.insert(name),
            None => {
                let slice = out.as_slice();
                if slice.iter().any(|(existing, _)| *existing == name) {
                    false
                } else {
                    if slice.len() >= 8 {
                        let mut set = std::collections::HashSet::with_capacity(16);
                        for &(existing, _) in slice {
                            set.insert(existing);
                        }
                        set.insert(name);
                        seen = Some(set);
                    }
                    true
                }
            }
        };
        if is_new {
            out.push((name, value));
        }
    }
    out
}

/// Key/value access for raw or cleaned attribute slices.
pub(crate) trait AttrPair {
    fn key(&self) -> &str;
    fn value(&self) -> &str;
}

impl AttrPair for BorrowedAttr<'_> {
    #[inline]
    fn key(&self) -> &str {
        self.0.as_ref()
    }

    #[inline]
    fn value(&self) -> &str {
        self.1.as_ref()
    }
}

impl AttrPair for (&str, &str) {
    #[inline]
    fn key(&self) -> &str {
        self.0
    }

    #[inline]
    fn value(&self) -> &str {
        self.1
    }
}

/// Returns the value of an attribute.
pub(crate) fn attribute<'a, P: AttrPair>(attributes: &'a [P], name: &str) -> Option<&'a str> {
    attributes
        .iter()
        .find(|pair| pair.key() == name)
        .map(AttrPair::value)
}

/// Makes the attributes of a tree element from cleaned attributes.
pub(crate) fn to_attr(attributes: &[(&str, &str)]) -> Attr {
    to_attr_excluding(attributes, &[])
}

/// Makes the attributes of a tree element from cleaned attributes, skipping any
/// key listed in `exclude` without allocating or cloning it.
pub(crate) fn to_attr_excluding(attributes: &[(&str, &str)], exclude: &[&str]) -> Attr {
    if attributes.is_empty() {
        return Attr::default();
    }
    let mut id = Text::default();
    let mut classes: Vec<Text> = Vec::new();
    let mut epub_types: Option<&str> = None;
    let mut rest = Vec::new();
    for &(key, value) in attributes {
        weavon_ast::match_name! { key,
            "id" => id = weavon_core::shared::text_from(value),
            "class" => {
                if !value.is_empty() {
                    if !value.bytes().any(|b| b <= b' ' || b >= 0x80) {
                        classes.push(weavon_core::shared::text_from(value));
                    } else {
                        classes.extend(value.split_whitespace().map(Text::new));
                    }
                }
            },
            "epub:type" => {
                epub_types = Some(value);
                if !exclude.contains(&key) {
                    rest.push((weavon_core::shared::text_from(key), weavon_core::shared::text_from(value)));
                }
            },
            _ => {
                if !exclude.contains(&key) {
                    rest.push((weavon_core::shared::text_from(key), weavon_core::shared::text_from(value)));
                }
            }
        }
    }
    if let Some(types) = epub_types {
        classes.extend(types.split_whitespace().map(Text::new));
    }
    Attr::new(id, classes, rest)
}

/// Escapes the characters that Pandoc escapes in a URL.
#[inline]
pub(crate) fn escape_uri(url: &str) -> Text {
    let needs_escape = |b: u8| {
        b <= 0x20
            || b >= 0x80
            || matches!(
                b,
                b'<' | b'>' | b'|' | b'"' | b'{' | b'}' | b'[' | b']' | b'^' | b'`'
            )
    };
    if !url.bytes().any(needs_escape) {
        return weavon_core::shared::text_from(url);
    }
    weavon_html_reader_cold::special::escape_uri_cold(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inlines(text: &str, extensions: &[Extension]) -> Vec<Inline> {
        let mut out = Inlines::new();
        text_inlines(
            text,
            TextMode::Normal,
            Extensions::from_list(extensions),
            &mut out,
        );
        out.into_exact()
    }

    fn word(text: &str) -> Inline {
        Inline::Str(weavon_ast::Text::new(text))
    }
    #[test]
    fn splits_text_at_spaces_and_newlines() {
        assert_eq!(
            inlines("tab\there  nl\n\n  two \u{c} \u{a0}", &[]),
            vec![
                word("tab"),
                Inline::Space,
                word("here"),
                Inline::Space,
                word("nl"),
                Inline::SoftBreak,
                word("two"),
                Inline::Space,
                word("\u{c}"),
                Inline::Space,
                word("\u{a0}"),
            ]
        );
    }

    #[test]
    fn joins_neighbours_as_the_builder_does() {
        let mut list = Inlines::new();
        for inline in [
            word("a"),
            word("b"),
            Inline::Space,
            Inline::LineBreak,
            Inline::Space,
            Inline::Strikeout(vec![word("s")]),
            Inline::Strikeout(vec![word("k")]),
            Inline::SoftBreak,
            Inline::Space,
        ] {
            list.push(inline);
        }
        assert_eq!(
            list.0,
            vec![
                word("ab"),
                Inline::LineBreak,
                Inline::Strikeout(vec![word("s"), word("k")]),
                Inline::SoftBreak,
            ]
        );
    }

    #[test]
    fn extracts_spaces_from_an_element() {
        let content = Inlines(vec![Inline::Space, word("x"), Inline::SoftBreak]);
        assert_eq!(
            content.wrap_extracting_spaces(Inline::Strong).0,
            vec![
                Inline::Space,
                Inline::Strong(vec![word("x")]),
                Inline::SoftBreak
            ]
        );
        let only_space = Inlines(vec![Inline::Space]);
        assert_eq!(
            only_space.wrap_extracting_spaces(Inline::Emph).0,
            vec![Inline::Space, Inline::Emph(vec![]), Inline::Space]
        );
    }

    #[test]
    fn cleans_attributes() {
        let raw: Vec<BorrowedAttr<'_>> = [
            ("data-foo", "1"),
            ("data-id", "2"),
            ("xml:lang", "en"),
            ("lang", "de"),
            ("id", "a"),
            ("id", "b"),
            ("class", " x  y "),
        ]
        .iter()
        .map(|&(key, value)| {
            (
                std::borrow::Cow::Borrowed(key),
                std::borrow::Cow::Borrowed(value),
            )
        })
        .collect();
        let clean = clean_attributes(&raw);
        let attr = to_attr(&clean);
        assert_eq!(attr.id, "a");
        assert_eq!(attr.classes, vec!["x", "y"]);
        assert_eq!(
            attr.attributes,
            vec![
                (Text::new("foo"), Text::new("1")),
                (Text::new("data-id"), Text::new("2")),
                (Text::new("lang"), Text::new("en")),
            ]
        );
    }
}
