//! The tag tokenizer: a port of `tagsoup` 0.14.8 (`Text.HTML.TagSoup.Specification`
//! and `Text.HTML.TagSoup.Implementation`), the library that Pandoc reads HTML with.
//!
//! The tokenizer is lenient. It never fails: broken markup becomes text, a
//! comment or a tag with odd attributes, exactly as `tagsoup` gives them,
//! because the tree that Pandoc builds depends on the exact token list.
//!
//! The port joins the two upstream steps (the character state machine and the
//! grouping of its output) into one pass, so that memory use is linear in the
//! number of tokens and not in the number of characters.

use std::borrow::Cow;

use weavon_ast::Text;
use weavon_core::shared::show_string;
pub use weavon_tagsoup_core::{
    AttrRange, CompactAttr, CompactKind, CompactToken, CompactTokenView, CompactTokens, TextSpan,
    is_haskell_alpha, tokenize_compact,
};

/// One token of the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    /// An open tag with its attributes in source order.
    Open(Text, Vec<(Text, Text)>),
    /// A close tag.
    Close(Text),
    /// Text. It is never empty.
    Text(Text),
    /// A comment.
    Comment(Text),
}

/// A token with the position of its first character.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// The token type and its content.
    pub kind: TokenKind,
    /// The 1-based line.
    pub line: u32,
    /// The 1-based column. A tab moves to the next multiple of 8, plus 1.
    pub column: u32,
    /// Byte range of a markup token in the input.
    pub bytes: std::ops::Range<usize>,
}

/// A borrowed attribute key and value pair.
pub type BorrowedAttr<'a> = (Cow<'a, str>, Cow<'a, str>);

/// One borrowed token of the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BorrowedTokenKind<'a> {
    /// An open tag with the range of its attributes in [`BorrowedTokens::attrs`].
    Open(Cow<'a, str>, AttrRange),
    /// A close tag.
    Close(Cow<'a, str>),
    /// Text. It is never empty.
    Text(Cow<'a, str>),
    /// A comment.
    Comment(Cow<'a, str>),
}

/// A borrowed token with its byte span in the source input.
///
/// Line and column positions are computed lazily on demand with
/// [`line_column_at`] or [`BorrowedToken::position`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BorrowedToken<'a> {
    /// The token type and its content.
    pub kind: BorrowedTokenKind<'a>,
    /// Start and end byte offsets `(start, end)` of the token in the input.
    /// Offsets saturate at `u32::MAX` for inputs exceeding 4 GiB.
    pub bytes: (u32, u32),
}

impl BorrowedToken<'_> {
    /// Returns the start byte offset of this token in the input.
    #[inline]
    pub fn start_byte(&self) -> usize {
        self.bytes.0 as usize
    }

    /// Returns the end byte offset of this token in the input.
    #[inline]
    pub fn end_byte(&self) -> usize {
        self.bytes.1 as usize
    }

    /// Returns the byte range of this token in the input as `Range<usize>`.
    #[inline]
    pub fn byte_range(&self) -> std::ops::Range<usize> {
        self.bytes.0 as usize..self.bytes.1 as usize
    }

    /// Computes the 1-based `(line, column)` of this token in `input`.
    ///
    /// A tab advances to the next multiple of 8, plus 1.
    #[inline]
    pub fn position(&self, input: &str) -> (u32, u32) {
        line_column_at(input, self.start_byte())
    }
}

/// A byte-checkpoint index for constant-time 1-based `(line, column)` lookups.
///
/// Stores `(line, column)` at every 256-byte boundary so any lookup scans at
/// most 255 bytes, even on a single-line multi-megabyte input.
#[derive(Debug, Clone)]
pub struct LineIndex {
    checkpoints: Vec<(u32, u32)>,
}

impl LineIndex {
    const STRIDE: usize = 256;

    /// Builds a checkpoint index over `input` in one linear pass.
    pub fn new(input: &str) -> Self {
        let bytes = input.as_bytes();
        let count = bytes.len() / Self::STRIDE + 1;
        let mut checkpoints = Vec::with_capacity(count);
        let mut line = 1u32;
        let mut column = 1u32;
        checkpoints.push((line, column));
        let mut offset = 0usize;
        while offset + Self::STRIDE <= bytes.len() {
            advance_line_column(bytes, offset, offset + Self::STRIDE, &mut line, &mut column);
            offset += Self::STRIDE;
            checkpoints.push((line, column));
        }
        Self { checkpoints }
    }

    /// Returns the 1-based `(line, column)` at `byte_offset` in `input` in O(1) time.
    pub fn position(&self, input: &str, byte_offset: usize) -> (u32, u32) {
        let target = byte_offset.min(input.len());
        let chunk = (target / Self::STRIDE).min(self.checkpoints.len().saturating_sub(1));
        let (mut line, mut column) = self.checkpoints.get(chunk).copied().unwrap_or((1, 1));
        advance_line_column(
            input.as_bytes(),
            chunk * Self::STRIDE,
            target,
            &mut line,
            &mut column,
        );
        (line, column)
    }
}

/// Computes the 1-based `(line, column)` at `byte_offset` in `input`.
///
/// A tab moves to the next multiple of 8, plus 1, matching `tagsoup`.
/// `byte_offset` is clamped to `input.len()`.
pub fn line_column_at(input: &str, byte_offset: usize) -> (u32, u32) {
    let mut line = 1u32;
    let mut column = 1u32;
    advance_line_column(
        input.as_bytes(),
        0,
        byte_offset.min(input.len()),
        &mut line,
        &mut column,
    );
    (line, column)
}

#[inline]
fn advance_line_column(bytes: &[u8], start: usize, end: usize, line: &mut u32, column: &mut u32) {
    for &b in bytes.get(start..end).unwrap_or(&[]) {
        match b {
            b'\n' => {
                *line = line.saturating_add(1);
                *column = 1;
            }
            b'\t' => {
                let rest = column.saturating_sub(1) % 8;
                *column = column.saturating_add(8 - rest);
            }
            // A UTF-8 continuation byte is part of the character before it.
            _ if b & 0xC0 == 0x80 => {}
            _ => *column = column.saturating_add(1),
        }
    }
}

/// The borrowed token stream and flat attribute table returned by [`tokenize_borrowed`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BorrowedTokens<'a> {
    /// Tokens in source order.
    pub tokens: Vec<BorrowedToken<'a>>,
    /// All open-tag attributes stored contiguously in one vector.
    pub attrs: Vec<BorrowedAttr<'a>>,
}

impl<'a> BorrowedTokens<'a> {
    /// Returns the attribute slice for an open tag's [`AttrRange`].
    #[inline]
    pub fn attrs(&self, range: AttrRange) -> &[BorrowedAttr<'a>] {
        self.attrs.get(range.as_range()).unwrap_or_default()
    }

    /// Returns a mutable attribute slice for an open tag's [`AttrRange`].
    #[inline]
    pub fn attrs_mut(&mut self, range: AttrRange) -> &mut [BorrowedAttr<'a>] {
        self.attrs.get_mut(range.as_range()).unwrap_or_default()
    }
}

/// Splits `input` into zero-copy borrowed tokens with a flat attribute table.
///
/// Tag names, attribute names, plain text runs, plain comments, and attribute
/// values without decoded entities borrow directly from `input` as
/// [`Cow::Borrowed`].
pub fn tokenize_borrowed(input: &str) -> BorrowedTokens<'_> {
    tokenize_borrowed_with_canonical_hint(input).0
}

/// Like [`tokenize_borrowed`], also returning a conservative `all_canonical`
/// flag that is `true` when every tag and attribute name is already canonical
/// for HTML parsing.
pub fn tokenize_borrowed_with_canonical_hint(input: &str) -> (BorrowedTokens<'_>, bool) {
    let (compact, all_canonical) = tokenize_compact(input);
    let span_to_cow = |span: TextSpan| -> Cow<'_, str> {
        if let Some(borrowed) = compact.source_slice(input, span) {
            Cow::Borrowed(borrowed)
        } else {
            Cow::Owned(compact.resolve(input, span).to_owned())
        }
    };
    let mut tokens = Vec::with_capacity(compact.tokens.len());
    for &tok in &compact.tokens {
        let text = span_to_cow(tok.text);
        let kind = match tok.kind() {
            CompactKind::Open => BorrowedTokenKind::Open(text, tok.attr_range()),
            CompactKind::Close => BorrowedTokenKind::Close(text),
            CompactKind::Text => BorrowedTokenKind::Text(text),
            CompactKind::Comment => BorrowedTokenKind::Comment(text),
        };
        tokens.push(BorrowedToken {
            kind,
            bytes: tok.bytes,
        });
    }
    let mut attrs = Vec::with_capacity(compact.attrs.len());
    for &attr in &compact.attrs {
        attrs.push((span_to_cow(attr.key), span_to_cow(attr.value)));
    }
    (BorrowedTokens { tokens, attrs }, all_canonical)
}

/// Splits `input` into tokens.
pub fn tokenize(input: &str) -> Vec<Token> {
    let borrowed = tokenize_borrowed(input);
    let mut attrs = borrowed.attrs.into_iter();
    let mut out = Vec::with_capacity(borrowed.tokens.len());
    let cow_to_text = |c: Cow<'_, str>| match c {
        Cow::Borrowed(s) => weavon_core::shared::text_from(s),
        Cow::Owned(s) => weavon_core::shared::text_from(&s),
    };
    let bytes = input.as_bytes();
    let mut cursor = 0usize;
    let mut line = 1u32;
    let mut column = 1u32;
    for token in borrowed.tokens {
        let range = token.byte_range();
        let start = range.start.min(bytes.len());
        if start > cursor {
            advance_line_column(bytes, cursor, start, &mut line, &mut column);
            cursor = start;
        } else if start < cursor {
            (line, column) = line_column_at(input, start);
            cursor = start;
        }
        let kind = match token.kind {
            BorrowedTokenKind::Open(name, attr_range) => {
                let mut tag_attrs = Vec::with_capacity(attr_range.len());
                for _ in 0..attr_range.len() {
                    if let Some((key, value)) = attrs.next() {
                        tag_attrs.push((cow_to_text(key), cow_to_text(value)));
                    }
                }
                TokenKind::Open(cow_to_text(name), tag_attrs)
            }
            BorrowedTokenKind::Close(name) => TokenKind::Close(cow_to_text(name)),
            BorrowedTokenKind::Text(text) => TokenKind::Text(cow_to_text(text)),
            BorrowedTokenKind::Comment(text) => TokenKind::Comment(cow_to_text(text)),
        };
        out.push(Token {
            kind,
            line,
            column,
            bytes: range,
        });
    }
    out
}

/// Appends an open tag and its attributes to the output.
pub fn render_open(name: &str, attributes: &[(Text, Text)], out: &mut String) {
    render_open_with_end(
        name,
        attributes.iter().map(|(k, v)| (k.as_str(), v.as_str())),
        "",
        out,
    );
}

/// Appends an open tag and its borrowed attributes to the output.
pub fn render_open_borrowed(name: &str, attributes: &[BorrowedAttr<'_>], out: &mut String) {
    render_open_with_end(
        name,
        attributes.iter().map(|(k, v)| (k.as_ref(), v.as_ref())),
        "",
        out,
    );
}

/// Appends an open tag and its compact attributes to the output.
pub fn render_open_compact(
    name: &str,
    input: &str,
    tokens: &CompactTokens,
    range: AttrRange,
    out: &mut String,
) {
    render_open_with_end(
        name,
        tokens
            .raw_attrs(range)
            .iter()
            .map(|a| (tokens.resolve(input, a.key), tokens.resolve(input, a.value))),
        "",
        out,
    );
}

fn render_open_with_end<'a>(
    name: &str,
    attributes: impl IntoIterator<Item = (&'a str, &'a str)>,
    end: &str,
    out: &mut String,
) {
    out.push('<');
    out.push_str(name);
    for (key, value) in attributes {
        match (key.is_empty(), value.is_empty()) {
            (true, true) => out.push_str(" \"\""),
            (false, true) => {
                out.push(' ');
                out.push_str(key);
            }
            (true, false) => {
                out.push_str(" \"");
                escape_into(value, out);
                out.push('"');
            }
            (false, false) => {
                out.push(' ');
                out.push_str(key);
                out.push_str("=\"");
                escape_into(value, out);
                out.push('"');
            }
        }
    }
    if name.starts_with('?') {
        out.push_str(" ?");
    }
    out.push_str(end);
    out.push('>');
}

/// Selects the HTML tags that use special rendering rules.
pub struct RenderOptions {
    /// Tests a lowercase name for short empty tag syntax.
    pub minimize: fn(&str) -> bool,
    /// Tests a lowercase name for unescaped text content.
    pub raw: fn(&str) -> bool,
}

/// Appends the rendered HTML tokens to the output.
pub fn render(tokens: &[TokenKind], options: &RenderOptions, out: &mut String) {
    let mut tokens = tokens.iter().peekable();
    let mut raw_name = None;
    while let Some(token) = tokens.next() {
        match token {
            TokenKind::Open(name, attributes) => {
                let lowercase = name.to_ascii_lowercase();
                if matches!(tokens.peek(), Some(TokenKind::Close(close)) if close == name)
                    && (options.minimize)(&lowercase)
                {
                    render_open_with_end(
                        name,
                        attributes.iter().map(|(k, v)| (k.as_str(), v.as_str())),
                        " /",
                        out,
                    );
                    tokens.next();
                } else {
                    render_open(name, attributes, out);
                    if raw_name.is_none() && (options.raw)(&lowercase) {
                        raw_name = Some(name);
                    }
                }
            }
            TokenKind::Close(name) => {
                if raw_name == Some(name) {
                    raw_name = None;
                }
                render_close(name, out);
            }
            TokenKind::Text(text) if raw_name.is_some() => out.push_str(text),
            TokenKind::Text(text) => escape_into(text, out),
            TokenKind::Comment(text) => render_comment(text, out),
        }
    }
}

/// Renders a close tag.
pub fn render_close(name: &str, out: &mut String) {
    out.push_str("</");
    out.push_str(name);
    out.push('>');
}

/// Renders a comment. A `-->` inside the text becomes `-- >`.
pub fn render_comment(text: &str, out: &mut String) {
    out.push_str("<!--");
    out.push_str(&text.replace("-->", "-- >"));
    out.push_str("-->");
}

/// Escapes text as the `escapeXML` function of upstream does.
pub fn escape_into(text: &str, out: &mut String) {
    weavon_core::shared::escape_html_into(text, weavon_core::shared::Quotes::Both, out);
}

/// Shows a token as the Haskell function `show` does for a `tagsoup` tag.
/// Pandoc gives this text as its error message when it cannot read a token.
pub fn show_token(kind: &TokenKind) -> String {
    match kind {
        TokenKind::Open(name, attributes) => show_open(
            name,
            attributes.iter().map(|(k, v)| (k.as_str(), v.as_str())),
        ),
        TokenKind::Close(name) => weavon_ast::join_text!("TagClose ", show_string(name)),
        TokenKind::Text(text) => weavon_ast::join_text!("TagText ", show_string(text)),
        TokenKind::Comment(text) => weavon_ast::join_text!("TagComment ", show_string(text)),
    }
}

/// Shows a borrowed token as the Haskell function `show` does for a `tagsoup` tag.
pub fn show_borrowed_token(kind: &BorrowedTokenKind<'_>, attrs: &[BorrowedAttr<'_>]) -> String {
    match kind {
        BorrowedTokenKind::Open(name, range) => show_open(
            name,
            attrs
                .get(range.as_range())
                .unwrap_or_default()
                .iter()
                .map(|(k, v)| (k.as_ref(), v.as_ref())),
        ),
        BorrowedTokenKind::Close(name) => weavon_ast::join_text!("TagClose ", show_string(name)),
        BorrowedTokenKind::Text(text) => weavon_ast::join_text!("TagText ", show_string(text)),
        BorrowedTokenKind::Comment(text) => {
            weavon_ast::join_text!("TagComment ", show_string(text))
        }
    }
}

/// Shows a compact token as the Haskell function `show` does for a `tagsoup` tag.
pub fn show_compact_token(input: &str, tokens: &CompactTokens, index: usize) -> String {
    match tokens.view(input, index) {
        Some(CompactTokenView::Open(name, range)) => show_open(
            name,
            tokens
                .raw_attrs(range)
                .iter()
                .map(|a| (tokens.resolve(input, a.key), tokens.resolve(input, a.value))),
        ),
        Some(CompactTokenView::Close(name)) => {
            weavon_ast::join_text!("TagClose ", show_string(name))
        }
        Some(CompactTokenView::Text(text)) => weavon_ast::join_text!("TagText ", show_string(text)),
        Some(CompactTokenView::Comment(text)) => {
            weavon_ast::join_text!("TagComment ", show_string(text))
        }
        None => String::new(),
    }
}

fn show_open<'a>(name: &str, attributes: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut out = String::new();
    out.push_str("TagOpen ");
    out.push_str(&show_string(name));
    out.push_str(" [");
    for (index, (key, value)) in attributes.into_iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push('(');
        out.push_str(&show_string(key));
        out.push(',');
        out.push_str(&show_string(value));
        out.push(')');
    }
    out.push(']');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> prints this text for `<dfn><button rowspan="2" data-k="v"></button></dfn>`.
    #[test]
    fn shows_a_token_as_haskell_does() {
        let token = open("button", &[("rowspan", "2"), ("data-k", "v")]);
        assert_eq!(
            show_token(&token),
            r#"TagOpen "button" [("rowspan","2"),("data-k","v")]"#
        );
        assert_eq!(show_token(&close("div")), r#"TagClose "div""#);
        assert_eq!(
            show_token(&text("a\"b\n\u{e9}1")),
            r#"TagText "a\"b\n\233\&1""#
        );
    }

    fn kinds(input: &str) -> Vec<TokenKind> {
        tokenize(input)
            .into_iter()
            .map(|token| token.kind)
            .collect()
    }

    fn open(name: &str, attributes: &[(&str, &str)]) -> TokenKind {
        TokenKind::Open(
            weavon_ast::Text::new(name),
            attributes
                .iter()
                .map(|(key, value)| (Text::new(key), Text::new(value)))
                .collect(),
        )
    }

    fn text(value: &str) -> TokenKind {
        TokenKind::Text(weavon_ast::Text::new(value))
    }

    fn close(name: &str) -> TokenKind {
        TokenKind::Close(weavon_ast::Text::new(name))
    }

    #[test]
    fn malformed_numeric_references_preserve_token_byte_ranges() {
        for prefix in ["&#;", "&#x "] {
            let input = format!("{prefix}<math><mi>é</mi></math>");
            let tokens = tokenize(&input);
            let markup: Vec<_> = tokens
                .iter()
                .filter(|token| !matches!(token.kind, TokenKind::Text(_)))
                .map(|token| input.get(token.bytes.clone()))
                .collect();
            assert_eq!(
                markup,
                [Some("<math>"), Some("<mi>"), Some("</mi>"), Some("</math>")]
            );
            assert_eq!(tokens[0].kind, text(prefix));
        }
    }

    #[test]
    fn reads_tags_text_and_positions() {
        let tokens = tokenize("<p>a\n\t<b x=1>c</b>");
        let positions: Vec<(u32, u32)> = tokens.iter().map(|t| (t.line, t.column)).collect();
        assert_eq!(positions, vec![(1, 1), (1, 4), (2, 9), (2, 16), (2, 17)]);
        assert_eq!(
            kinds("<p>a\n\t<b x=1>c</b>"),
            vec![
                open("p", &[]),
                text("a\n\t"),
                open("b", &[("x", "1")]),
                text("c"),
                close("b"),
            ]
        );
    }

    // The expected values come from Pandoc with `-f html+raw_html`.
    #[test]
    fn reads_attribute_forms() {
        assert_eq!(
            kinds("<foo a=\"1\" b='2' c=3 d e=\"\" \"q\" x=y/>"),
            vec![open(
                "foo",
                &[
                    ("a", "1"),
                    ("b", "2"),
                    ("c", "3"),
                    ("d", ""),
                    ("e", ""),
                    ("\"q\"", ""),
                    ("x", "y/")
                ]
            )]
        );
        assert_eq!(kinds("<b =x>"), vec![open("b", &[("=x", "")])]);
        assert_eq!(kinds("<b x= >"), vec![open("b", &[("x", "")])]);
        assert_eq!(
            kinds("<b x=a\"b y=c'd>"),
            vec![open("b", &[("x", "a\"b"), ("y", "c'd")])]
        );
        assert_eq!(kinds("<bar/>"), vec![open("bar", &[]), close("bar")]);
        assert_eq!(
            kinds("</b c>x</b/>"),
            vec![close("b"), text("x"), close("b")]
        );
        assert_eq!(kinds("<a</p>"), vec![open("a<", &[("p", "")])]);
        assert_eq!(kinds("<a href=\"x"), vec![open("a", &[("href", "x")])]);
    }

    #[test]
    fn reads_declarations_and_processing_instructions() {
        assert_eq!(
            kinds("<!DOCTYPE html PUBLIC \"a b\">"),
            vec![open(
                "!DOCTYPE",
                &[("html", ""), ("PUBLIC", ""), ("", "a b")]
            )]
        );
        assert_eq!(
            kinds("<?xml version=\"1.0\"?>x"),
            vec![open("?xml", &[("version", "1.0")]), text("x")]
        );
        assert_eq!(kinds("a<![CDATA[c<b>]]>d"), vec![text("ac<b>d")]);
        assert_eq!(kinds("<?> <? k ?>"), vec![text("<?> <? k ?>")]);
    }

    #[test]
    fn reads_broken_markup_as_text() {
        assert_eq!(
            kinds("a < b <> c </> d <1"),
            vec![text("a < b <> c </> d <1")]
        );
        assert_eq!(kinds("x</"), vec![text("x</")]);
        assert_eq!(
            kinds("</ f><!><!x>"),
            vec![
                TokenKind::Comment(" f".into()),
                TokenKind::Comment(weavon_ast::Text::default()),
                open("!x", &[]),
            ]
        );
    }

    #[test]
    fn reads_comments() {
        let comment = |text: &str| TokenKind::Comment(weavon_ast::Text::new(text));
        assert_eq!(kinds("<!----->"), vec![comment("-")]);
        assert_eq!(kinds("<!--->"), vec![comment("")]);
        assert_eq!(kinds("<!-->"), vec![comment("")]);
        assert_eq!(kinds("<!-- x -- y -->"), vec![comment(" x -- y ")]);
        assert_eq!(kinds("<!-- x --!>"), vec![comment(" x ")]);
        assert_eq!(kinds("<!--x-- >"), vec![comment("x-- ")]);
        assert_eq!(kinds("<!-- open</p>"), vec![comment(" open</p>")]);
    }

    #[test]
    fn reads_character_references() {
        assert_eq!(
            kinds("&amp; &copy &nosuch; &#65; &#x41 x"),
            vec![text("& \u{a9} &nosuch; A A x")]
        );
        assert_eq!(kinds("&#0;&#x110000;&#xD800;"), vec![text("\0?\u{fffd}")]);
        assert_eq!(
            kinds("&#x; &# &#xZ; &#x41g"),
            vec![text("&#x; &# &#xZ; Ag")]
        );
        assert_eq!(
            kinds("&ampx; &amp= &copy1 &lt&gt & &; &&amp;"),
            vec![text("&ampx; &= &copy1 <> & &; &&")]
        );
        assert_eq!(
            kinds("<a href=\"a?b=1&copy=2&reg;&c=3\" t='&quot;&#65;'>"),
            vec![open(
                "a",
                &[("href", "a?b=1\u{a9}=2\u{ae}&c=3"), ("t", "\"A")]
            )]
        );
    }

    #[test]
    fn reads_a_script_body_as_one_text() {
        assert_eq!(
            kinds("<script type=\"x\">if (a<b) { \"</p>\" }</SCRIPT>z"),
            vec![
                open("script", &[("type", "x")]),
                text("if (a<b) { \"</p>\" }"),
                close("SCRIPT"),
                text("z"),
            ]
        );
        assert_eq!(
            kinds("<script/>a<b>"),
            vec![
                open("script", &[]),
                close("script"),
                text("a"),
                open("b", &[])
            ]
        );
    }

    #[test]
    fn renders_tags() {
        let mut out = String::new();
        render_open(
            "b",
            &[
                ("x".into(), "a\"b".into()),
                ("y".into(), "c'd".into()),
                ("e".into(), weavon_ast::Text::default()),
            ],
            &mut out,
        );
        render_close("b", &mut out);
        render_comment("x-->y", &mut out);
        assert_eq!(out, "<b x=\"a&quot;b\" y=\"c&#39;d\" e></b><!--x-- >y-->");
    }

    #[test]
    fn borrowed_tokenizer_borrows_plain_html_without_owned_strings() {
        let html = "<p class=\"lead\">Hello <a href=\"https://example.com?a=1&b=2\" title=\"T\">world</a><!-- note --></p>";
        let borrowed = tokenize_borrowed(html);
        for token in &borrowed.tokens {
            match &token.kind {
                BorrowedTokenKind::Open(name, range) => {
                    assert!(matches!(name, Cow::Borrowed(_)), "tag {name:?} was owned");
                    for (k, v) in borrowed.attrs(*range) {
                        assert!(matches!(k, Cow::Borrowed(_)), "key {k:?} was owned");
                        assert!(matches!(v, Cow::Borrowed(_)), "val {v:?} was owned");
                    }
                }
                BorrowedTokenKind::Close(name) => {
                    assert!(matches!(name, Cow::Borrowed(_)), "close {name:?} was owned");
                }
                BorrowedTokenKind::Text(text) => {
                    assert!(matches!(text, Cow::Borrowed(_)), "text {text:?} was owned");
                }
                BorrowedTokenKind::Comment(text) => {
                    assert!(
                        matches!(text, Cow::Borrowed(_)),
                        "comment {text:?} was owned"
                    );
                }
            }
        }
        let mut rendered = String::new();
        if let BorrowedTokenKind::Open(name, range) = &borrowed.tokens[0].kind {
            render_open_borrowed(name, borrowed.attrs(*range), &mut rendered);
        }
        assert_eq!(rendered, "<p class=\"lead\">");
        assert_eq!(
            show_borrowed_token(&borrowed.tokens[0].kind, &borrowed.attrs),
            r#"TagOpen "p" [("class","lead")]"#
        );
    }

    #[test]
    fn line_index_matches_direct_positions_across_checkpoints() {
        let mut input = String::new();
        for (checkpoint, character) in [(256, 'é'), (512, '界'), (768, '🦀'), (1024, '🦀')] {
            input.push_str("\nleft\tright");
            input.push_str(&"x".repeat(checkpoint - 1 - input.len()));
            input.push(character);
        }
        input.push_str("\n\tend");

        let index = LineIndex::new(&input);
        for offset in 0..=input.len() + 1 {
            assert_eq!(
                index.position(&input, offset),
                line_column_at(&input, offset),
                "Byte offset {offset}"
            );
        }
    }

    #[test]
    fn borrowed_token_is_compact_and_computes_lazy_positions() {
        assert!(
            std::mem::size_of::<BorrowedToken<'_>>() <= 48,
            "BorrowedToken grew to {} bytes",
            std::mem::size_of::<BorrowedToken<'_>>()
        );
        let input = "<p>é\n\t<b x=1>c</b>";
        let borrowed = tokenize_borrowed(input);
        let owned = tokenize(input);
        assert_eq!(borrowed.tokens.len(), owned.len());
        for (b, o) in borrowed.tokens.iter().zip(&owned) {
            assert_eq!(b.position(input), (o.line, o.column));
            assert_eq!(b.byte_range(), o.bytes);
            assert_eq!(b.start_byte(), o.bytes.start);
            assert_eq!(b.end_byte(), o.bytes.end);
        }
        assert_eq!(line_column_at("a\tb\nc", 0), (1, 1));
        assert_eq!(line_column_at("a\tb\nc", 2), (1, 9));
        assert_eq!(line_column_at("a\tb\nc", 4), (2, 1));
        assert_eq!(line_column_at("a\tb\nc", 999), (2, 2));
    }
}
