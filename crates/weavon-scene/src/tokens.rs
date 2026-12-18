//! The tokens of a leaf and of the runs of its source paragraphs.
//!
//! A leaf (a paragraph, a heading, a term, a code block or a meta value)
//! splits into words, spaces, breaks, and one object token for each `Note`,
//! `Image` and `Math`. A word of a script with no spaces (for example
//! Chinese) splits into its units, so an edit of one character changes one
//! token. The runs of a source paragraph split in the same way, so the
//! tokens of a tree leaf and of its runs can align.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::align::{SpacelessTokens, contains_spaceless_script};
use weavon_ast::{Block, Inline, MetaValue, QuoteType, Text};

use crate::ids::{DrawingId, ParaId};
use crate::para::{BreakKind, Run, RunKind};
use crate::tree::{NodeRef, TreeNode, custom_style};

/// The kind of a token.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// A word, or one unit of a script with no spaces.
    Word,
    /// One or more spaces.
    Space,
    /// A line break.
    Break,
    /// A note reference.
    Note,
    /// A picture.
    Image {
        /// The key of the picture path.
        key: u64,
    },
    /// An equation.
    Math,
}

/// The inline markup of a token in the tree.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Markup {
    /// The markup flags, see the `Markup` constants.
    pub flags: u16,
    /// The index of the `custom-style` of the nearest `Span` in
    /// [`LeafTokens::styles`], plus one, or zero.
    pub style: u32,
}

impl Markup {
    /// The token is in a `Strong`.
    pub const STRONG: u16 = 1;
    /// The token is in an `Emph`.
    pub const EMPH: u16 = 1 << 1;
    /// The token is in an `Underline`.
    pub const UNDERLINE: u16 = 1 << 2;
    /// The token is in a `Strikeout`.
    pub const STRIKEOUT: u16 = 1 << 3;
    /// The token is in a `Superscript`.
    pub const SUPERSCRIPT: u16 = 1 << 4;
    /// The token is in a `Subscript`.
    pub const SUBSCRIPT: u16 = 1 << 5;
    /// `SmallCaps`.
    pub const SMALL_CAPS: u16 = 1 << 6;
    /// `Code` or `RawInline`.
    pub const CODE: u16 = 1 << 7;
    /// The token is in a `Link`.
    pub const LINK: u16 = 1 << 8;
}

/// A token of a leaf.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// A word, a space or another kind of token.
    pub kind: TokenKind,
    /// The text of the token in [`LeafTokens::text`].
    pub text: Range<u32>,
    /// The inline markup around the token.
    pub markup: Markup,
    key: u64,
}

impl Token {
    /// A key of the kind and the text. Equal tokens have equal keys.
    pub fn key(&self) -> u64 {
        self.key
    }
}

/// The tokens of a leaf, with the text that their ranges point into.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LeafTokens {
    text: String,
    tokens: Vec<Token>,
    styles: Vec<Text>,
}

impl LeafTokens {
    /// The text of the leaf.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The tokens of the leaf, in order.
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    /// The text of one token.
    pub fn token_text(&self, token: &Token) -> &str {
        self.text
            .get(token.text.start as usize..token.text.end as usize)
            .unwrap_or("")
    }

    /// The `custom-style` names of the `Span` elements of the leaf.
    pub fn styles(&self) -> &[Text] {
        &self.styles
    }

    /// The `custom-style` of a markup.
    pub fn style_of(&self, markup: Markup) -> Option<&str> {
        let index = (markup.style as usize).checked_sub(1)?;
        self.styles.get(index).map(Text::as_str)
    }

    /// The number of bytes that the tokens use.
    pub fn bytes(&self) -> usize {
        self.text.len() + self.tokens.len() * std::mem::size_of::<Token>()
    }
}

fn hash_of(kind: u8, text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    kind.hash(&mut hasher);
    text.hash(&mut hasher);
    hasher.finish()
}

/// The key of a picture path. A tree `Image` and a source drawing with the
/// same path have the same key.
pub fn image_key(src: &str) -> u64 {
    hash_of(4, src)
}

fn kind_key(kind: TokenKind) -> u64 {
    match kind {
        TokenKind::Space => hash_of(1, ""),
        TokenKind::Break => hash_of(2, ""),
        TokenKind::Note => hash_of(3, ""),
        TokenKind::Image { key } => key,
        TokenKind::Math => hash_of(5, ""),
        TokenKind::Word => hash_of(0, ""),
    }
}

struct Tokenizer {
    out: LeafTokens,
    word: Option<(usize, Markup)>,
}

impl Tokenizer {
    fn new() -> Self {
        Self {
            out: LeafTokens::default(),
            word: None,
        }
    }

    fn close(&mut self) {
        if let Some((start, markup)) = self.word.take() {
            let end = self.out.text.len();
            let key = hash_of(0, self.out.text.at(start..end));
            self.out.tokens.push(Token {
                kind: TokenKind::Word,
                text: start as u32..end as u32,
                markup,
                key,
            });
        }
    }

    fn push(&mut self, kind: TokenKind, text: &str, markup: Markup) {
        self.close();
        let start = self.out.text.len();
        self.out.text.push_str(text);
        let end = self.out.text.len();
        let key = if kind == TokenKind::Word {
            hash_of(0, text)
        } else {
            kind_key(kind)
        };
        self.out.tokens.push(Token {
            kind,
            text: start as u32..end as u32,
            markup,
            key,
        });
    }

    fn space(&mut self, markup: Markup) {
        self.close();
        if self
            .out
            .tokens
            .last()
            .is_some_and(|t| t.kind == TokenKind::Space)
        {
            return;
        }
        self.push(TokenKind::Space, " ", markup);
    }

    fn text(&mut self, text: &str, markup: Markup) {
        for piece in SpacelessTokens::new(text) {
            if contains_spaceless_script(piece) {
                self.push(TokenKind::Word, piece, markup);
                continue;
            }
            for ch in piece.chars() {
                if ch == '\n' {
                    self.push(TokenKind::Break, "\n", markup);
                } else if ch.is_whitespace() {
                    self.space(markup);
                } else {
                    if self.word.is_none() {
                        self.word = Some((self.out.text.len(), markup));
                    }
                    self.out.text.push(ch);
                }
            }
        }
    }

    fn finish(mut self) -> LeafTokens {
        self.close();
        self.out
    }
}

/// The tokens of the inlines of a leaf. A note body is not part of them:
/// each `Note` is one token.
pub fn inline_tokens(inlines: &[Inline]) -> LeafTokens {
    let mut tokenizer = Tokenizer::new();
    add_inlines(&mut tokenizer, inlines, Markup::default());
    tokenizer.finish()
}

struct Level<'a> {
    rest: std::slice::Iter<'a, Inline>,
    markup: Markup,
    close: &'static str,
}

fn add_inlines(t: &mut Tokenizer, inlines: &[Inline], markup: Markup) {
    let mut stack = vec![Level {
        rest: inlines.iter(),
        markup,
        close: "",
    }];
    while let Some(level) = stack.last_mut() {
        let markup = level.markup;
        let Some(inline) = level.rest.next() else {
            let close = level.close;
            stack.pop();
            if let Some(parent) = stack.last() {
                t.text(close, parent.markup);
            }
            continue;
        };
        match inline {
            Inline::Str(text) => t.text(text, markup),
            Inline::Space | Inline::SoftBreak => t.space(markup),
            Inline::LineBreak => t.push(TokenKind::Break, "\n", markup),
            Inline::Note(_) => t.push(TokenKind::Note, "", markup),
            Inline::Image(b) => t.push(
                TokenKind::Image {
                    key: image_key(&b.2.url),
                },
                "",
                markup,
            ),
            Inline::Math(_, text) => t.push(TokenKind::Math, text, markup),
            Inline::Code(b) => t.text(
                &b.1,
                Markup {
                    flags: markup.flags | Markup::CODE,
                    ..markup
                },
            ),
            Inline::RawInline(b) => t.text(
                &b.1,
                Markup {
                    flags: markup.flags | Markup::CODE,
                    ..markup
                },
            ),
            other => {
                let (children, flags, open, close, style) = nested(other, &mut t.out.styles);
                t.text(open, markup);
                let style = style.unwrap_or(markup.style);
                stack.push(Level {
                    rest: children.iter(),
                    markup: Markup {
                        flags: markup.flags | flags,
                        style,
                    },
                    close,
                });
            }
        }
    }
}

fn nested<'a>(
    inline: &'a Inline,
    styles: &mut Vec<Text>,
) -> (&'a [Inline], u16, &'static str, &'static str, Option<u32>) {
    match inline {
        Inline::Emph(c) => (c, Markup::EMPH, "", "", None),
        Inline::Underline(c) => (c, Markup::UNDERLINE, "", "", None),
        Inline::Strong(c) => (c, Markup::STRONG, "", "", None),
        Inline::Strikeout(c) => (c, Markup::STRIKEOUT, "", "", None),
        Inline::Superscript(c) => (c, Markup::SUPERSCRIPT, "", "", None),
        Inline::Subscript(c) => (c, Markup::SUBSCRIPT, "", "", None),
        Inline::SmallCaps(c) => (c, Markup::SMALL_CAPS, "", "", None),
        Inline::Quoted(QuoteType::SingleQuote, c) => (c, 0, "\u{2018}", "\u{2019}", None),
        Inline::Quoted(QuoteType::DoubleQuote, c) => (c, 0, "\u{201C}", "\u{201D}", None),
        Inline::Cite(b) => (&b.1, 0, "", "", None),
        Inline::Link(b) => (&b.1, Markup::LINK, "", "", None),
        Inline::Span(b) => {
            let style = custom_style(&b.0.attributes).map(|name| {
                let index = match styles.iter().position(|s| s == name) {
                    Some(index) => index,
                    None => {
                        styles.push(name.into());
                        styles.len() - 1
                    }
                };
                index as u32 + 1
            });
            (&b.1, 0, "", "", style)
        }
        _ => (&[], 0, "", "", None),
    }
}

/// The tokens of a text with line breaks, for a code block or a raw block.
pub fn text_tokens(text: &str) -> LeafTokens {
    let mut tokenizer = Tokenizer::new();
    tokenizer.text(text, Markup::default());
    tokenizer.finish()
}

/// The tokens of a leaf node, or `None` for a node that is not a leaf.
pub fn node_tokens(node: &TreeNode<'_>) -> Option<LeafTokens> {
    if let Some(inlines) = node.inlines() {
        return Some(inline_tokens(inlines));
    }
    match node.node {
        NodeRef::Block(Block::CodeBlock(b)) => Some(text_tokens(&b.1)),
        NodeRef::Block(Block::RawBlock(b)) => Some(text_tokens(&b.1)),
        NodeRef::Block(Block::LineBlock(lines)) => {
            let mut tokenizer = Tokenizer::new();
            for (index, line) in lines.iter().enumerate() {
                if index > 0 {
                    tokenizer.push(TokenKind::Break, "\n", Markup::default());
                }
                add_inlines(&mut tokenizer, line, Markup::default());
            }
            Some(tokenizer.finish())
        }
        NodeRef::Block(Block::HorizontalRule) => Some(LeafTokens::default()),
        NodeRef::Meta(MetaValue::MetaString(text)) => Some(text_tokens(text)),
        NodeRef::Meta(MetaValue::MetaBool(_)) => Some(LeafTokens::default()),
        _ => None,
    }
}

/// The tokens of a leaf block, or `None` for a container.
pub fn leaf_tokens(block: &Block) -> Option<LeafTokens> {
    let node = TreeNode {
        node: NodeRef::Block(block),
        parent: None,
        slot: crate::tree::Slot::Top,
        index: 0,
        end: 1,
        key: crate::ids::BlockKey(0),
        role: crate::style::Role::of(block),
        custom_style: None,
    };
    node_tokens(&node)
}

/// A place in the runs of a paragraph: a run and a byte offset in its text.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunPos {
    /// The index of the run in the paragraph.
    pub run: u32,
    /// The byte offset in the text of the run. Zero for a run with no text.
    pub offset: u32,
}

impl RunPos {
    /// A place.
    pub fn new(run: u32, offset: u32) -> Self {
        Self { run, offset }
    }
}

/// The kind of a token of the runs.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunTokenKind {
    /// A word, or one unit of a script with no spaces.
    Word,
    /// One or more spaces.
    Space,
    /// A tab character.
    Tab,
    /// A positional tab. No tree token matches it.
    PositionalTab,
    /// A break run.
    Break {
        /// A line, page, column or text wrapping break.
        kind: BreakKind,
    },
    /// The end of a paragraph inside a leaf from more than one paragraph.
    ParaEnd,
    /// A note reference.
    Note,
    /// A picture.
    Image {
        /// The key of the picture path.
        key: u64,
    },
    /// An equation.
    Math,
}

/// A token of the runs of a source paragraph.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunToken {
    /// A word, a space or another kind of run token.
    pub kind: RunTokenKind,
    /// The paragraph.
    pub para: ParaId,
    /// The position of the first byte.
    pub start: RunPos,
    /// The end, after the last byte.
    pub end: RunPos,
    key: u64,
}

impl RunToken {
    /// `true` when `token` of the tree can be drawn with this run token: an
    /// equal word, a space for a space or a tab, a break for any break or a
    /// paragraph end, and the same object.
    pub fn matches(&self, token: &Token) -> bool {
        match (token.kind, self.kind) {
            (TokenKind::Word, RunTokenKind::Word) => token.key == self.key,
            (TokenKind::Space, RunTokenKind::Space | RunTokenKind::Tab) => true,
            (TokenKind::Break, RunTokenKind::Break { .. } | RunTokenKind::ParaEnd) => true,
            (TokenKind::Note, RunTokenKind::Note) => true,
            (TokenKind::Image { key }, RunTokenKind::Image { key: run }) => key == run,
            (TokenKind::Math, RunTokenKind::Math) => true,
            _ => false,
        }
    }
}

pub(crate) struct RunTokenizer<'f> {
    pub(crate) out: Vec<RunToken>,
    word: Option<(ParaId, RunPos, String, RunPos)>,
    image: &'f dyn Fn(DrawingId) -> Option<u64>,
}

impl<'f> RunTokenizer<'f> {
    pub(crate) fn new(image: &'f dyn Fn(DrawingId) -> Option<u64>) -> Self {
        Self {
            out: Vec::new(),
            word: None,
            image,
        }
    }

    fn close(&mut self) {
        if let Some((para, start, text, end)) = self.word.take() {
            self.out.push(RunToken {
                kind: RunTokenKind::Word,
                para,
                start,
                end,
                key: hash_of(0, &text),
            });
        }
    }

    fn push(&mut self, kind: RunTokenKind, para: ParaId, start: RunPos, end: RunPos, key: u64) {
        self.close();
        if kind == RunTokenKind::Space
            && self
                .out
                .last()
                .is_some_and(|t| t.kind == RunTokenKind::Space)
        {
            if let Some(last) = self.out.last_mut() {
                last.end = end;
            }
            return;
        }
        self.out.push(RunToken {
            kind,
            para,
            start,
            end,
            key,
        });
    }

    pub(crate) fn runs(&mut self, para: ParaId, runs: &[Run], range: Range<u32>) {
        for index in range {
            let Some(run) = runs.get(index as usize) else {
                break;
            };
            let at = RunPos::new(index, 0);
            match &run.kind {
                RunKind::Text { text } => self.text(para, index, text),
                RunKind::Tab => {
                    self.push(RunTokenKind::Tab, para, at, at, kind_key(TokenKind::Space))
                }
                RunKind::PositionalTab { .. } => {
                    self.push(RunTokenKind::PositionalTab, para, at, at, 0)
                }
                RunKind::Break { kind } => self.push(
                    RunTokenKind::Break { kind: *kind },
                    para,
                    at,
                    at,
                    kind_key(TokenKind::Break),
                ),
                RunKind::NoteRef { .. } => {
                    self.push(RunTokenKind::Note, para, at, at, kind_key(TokenKind::Note))
                }
                RunKind::Drawing { drawing } => {
                    if let Some(key) = (self.image)(*drawing) {
                        self.push(RunTokenKind::Image { key }, para, at, at, key);
                    }
                }
                RunKind::Math { .. } => {
                    self.push(RunTokenKind::Math, para, at, at, kind_key(TokenKind::Math))
                }
                _ => {}
            }
        }
        self.close();
    }

    fn text(&mut self, para: ParaId, run: u32, text: &str) {
        let mut offset = 0usize;
        for piece in SpacelessTokens::new(text) {
            if contains_spaceless_script(piece) {
                let start = RunPos::new(run, offset as u32);
                offset += piece.len();
                let end = RunPos::new(run, offset as u32);
                self.push(RunTokenKind::Word, para, start, end, hash_of(0, piece));
                continue;
            }
            for ch in piece.chars() {
                let start = RunPos::new(run, offset as u32);
                offset += ch.len_utf8();
                let end = RunPos::new(run, offset as u32);
                if ch == '\n' {
                    let key = kind_key(TokenKind::Break);
                    let kind = RunTokenKind::Break {
                        kind: BreakKind::Line,
                    };
                    self.push(kind, para, start, end, key);
                } else if ch.is_whitespace() {
                    self.push(
                        RunTokenKind::Space,
                        para,
                        start,
                        end,
                        kind_key(TokenKind::Space),
                    );
                } else {
                    match &mut self.word {
                        Some((_, _, word, word_end)) => {
                            word.push(ch);
                            *word_end = end;
                        }
                        None => self.word = Some((para, start, ch.to_string(), end)),
                    }
                }
            }
        }
    }

    pub(crate) fn para_end(&mut self, para: ParaId, at: RunPos) {
        self.close();
        self.out.push(RunToken {
            kind: RunTokenKind::ParaEnd,
            para,
            start: at,
            end: at,
            key: kind_key(TokenKind::Break),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon_ast::Attr;

    fn kinds(tokens: &LeafTokens) -> Vec<(TokenKind, &str)> {
        tokens
            .tokens()
            .iter()
            .map(|t| (t.kind, tokens.token_text(t)))
            .collect()
    }

    #[test]
    fn a_word_split_over_two_elements_is_one_token() {
        let inlines = vec![
            Inline::Strong(vec![Inline::Str("Hel".into())]),
            Inline::Str("lo".into()),
            Inline::Space,
            Inline::Str("world".into()),
        ];
        let tokens = inline_tokens(&inlines);
        assert_eq!(
            kinds(&tokens),
            [
                (TokenKind::Word, "Hello"),
                (TokenKind::Space, " "),
                (TokenKind::Word, "world")
            ]
        );
        assert_eq!(tokens.tokens()[0].markup.flags, Markup::STRONG);
    }

    #[test]
    fn spaceless_text_splits_into_units_and_objects_are_one_token() {
        let inlines = vec![
            Inline::Str("会议".into()),
            Inline::Note(vec![]),
            Inline::Span(Box::new((
                Attr {
                    attributes: vec![("custom-style".into(), "Key".into())],
                    ..Attr::default()
                },
                vec![Inline::Str("x".into())],
            ))),
        ];
        let tokens = inline_tokens(&inlines);
        let got: Vec<TokenKind> = tokens.tokens().iter().map(|t| t.kind).collect();
        assert_eq!(
            got,
            [
                TokenKind::Word,
                TokenKind::Word,
                TokenKind::Note,
                TokenKind::Word
            ]
        );
        assert_eq!(tokens.style_of(tokens.tokens()[3].markup), Some("Key"));
    }
}
