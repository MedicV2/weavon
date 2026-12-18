use super::*;
use weavon_ast::slicing::SliceExt as _;

/// One token kind. Compact and `Copy` with no heap allocations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A control word, without the backslash: `\emph` has text `\emph`.
    Word,
    /// A control symbol, without the backslash: `\%` is `Symbol('%')`.
    Symbol(char),
    /// A run of letters and digits.
    Letters,
    /// One character with no special meaning.
    Other(char),
    /// Spaces and tabs.
    Space,
    /// One end of line.
    Newline,
    /// An end of line and one or more blank lines: a paragraph break.
    Par,
    /// A comment, from `%` to the end of the line.
    Comment,
    /// `{`
    Open,
    /// `}`
    Close,
    /// `$`
    Dollar,
    /// `&`
    Tab,
    /// `#` with a parameter number, or 0 for a `#` without a digit.
    Param(u8),
    /// `^`
    Sup,
    /// `_`
    Sub,
    /// `~`
    Tilde,
    /// The body of `\verb` (with `trim_start`/`trim_end` delimiter bytes trimmed)
    /// or a verbatim argument (`\url`/`\href`, with `0, 0`).
    Verb { trim_start: u8, trim_end: u8 },
    /// An inline listing (`\lstinline`/`\mintinline`), index into `TextPool::inline_codes`.
    InlineCode(u32),
    /// The body of a verbatim environment, up to its `\end`.
    Verbatim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum KindTag {
    Word = 0,
    Symbol = 1,
    Letters = 2,
    Other = 3,
    Space = 4,
    Newline = 5,
    Par = 6,
    Comment = 7,
    Open = 8,
    Close = 9,
    Dollar = 10,
    Tab = 11,
    Param = 12,
    Sup = 13,
    Sub = 14,
    Tilde = 15,
    Verb = 16,
    InlineCode = 17,
    Verbatim = 18,
    /// Two or more ASCII `Letters` tokens separated by single `' '` spaces.
    /// `payload` holds the word count (`>= 2`), representing `2 * payload - 1`
    /// logical tokens (`Letters, Space, Letters, ...`).
    TextRun = 19,
}

/// The payload of an open or a close that is a group word.
const GROUP_WORD: u32 = 1;

impl Kind {
    #[inline]
    fn encode(self) -> (KindTag, u32) {
        match self {
            Kind::Word => (KindTag::Word, 0),
            Kind::Symbol(c) => (KindTag::Symbol, c as u32),
            Kind::Letters => (KindTag::Letters, 0),
            Kind::Other(c) => (KindTag::Other, c as u32),
            Kind::Space => (KindTag::Space, 0),
            Kind::Newline => (KindTag::Newline, 0),
            Kind::Par => (KindTag::Par, 0),
            Kind::Comment => (KindTag::Comment, 0),
            Kind::Open => (KindTag::Open, 0),
            Kind::Close => (KindTag::Close, 0),
            Kind::Dollar => (KindTag::Dollar, 0),
            Kind::Tab => (KindTag::Tab, 0),
            Kind::Param(n) => (KindTag::Param, u32::from(n)),
            Kind::Sup => (KindTag::Sup, 0),
            Kind::Sub => (KindTag::Sub, 0),
            Kind::Tilde => (KindTag::Tilde, 0),
            Kind::Verb {
                trim_start,
                trim_end,
            } => (
                KindTag::Verb,
                u32::from(trim_start) | (u32::from(trim_end) << 8),
            ),
            Kind::InlineCode(idx) => (KindTag::InlineCode, idx),
            Kind::Verbatim => (KindTag::Verbatim, 0),
        }
    }
}

/// A token with its source span and its macro expansion depth.
///
/// Line and column numbers are computed on demand from the byte offset in
/// `span` rather than stored per token, keeping `Tok` to 16 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tok {
    pub span: TextSpan,
    pub(super) payload: u32,
    /// The number of macro expansions that made this token. Source tokens have 0.
    pub depth: u16,
    pub(super) tag: KindTag,
    /// A control sequence copied by `\let` before it had a macro definition.
    pub frozen: bool,
}

impl Tok {
    #[inline(always)]
    pub const fn from_raw(tag: KindTag, payload: u32, span: TextSpan) -> Self {
        Self {
            span,
            payload,
            depth: 0,
            tag,
            frozen: false,
        }
    }

    #[inline(always)]
    pub fn tag(&self) -> KindTag {
        self.tag
    }

    /// The count of `bump` steps that read this token. A run of words is
    /// its words and the spaces between them.
    #[inline]
    pub fn bump_count(&self) -> usize {
        if self.tag == KindTag::TextRun {
            self.raw_payload() as usize * 2 - 1
        } else {
            1
        }
    }

    #[inline(always)]
    pub fn raw_payload(&self) -> u32 {
        self.payload
    }

    #[inline]
    pub fn new(kind: Kind, span: TextSpan) -> Self {
        let (tag, payload) = kind.encode();
        Self {
            span,
            payload,
            depth: 0,
            tag,
            frozen: false,
        }
    }

    #[inline]
    pub fn with_meta(kind: Kind, span: TextSpan, depth: u16, frozen: bool) -> Self {
        let (tag, payload) = kind.encode();
        Self {
            span,
            payload,
            depth,
            tag,
            frozen,
        }
    }

    #[inline]
    pub fn kind(&self) -> Kind {
        match self.tag {
            KindTag::Word => Kind::Word,
            KindTag::Symbol => Kind::Symbol(char::from_u32(self.payload).unwrap_or('\0')),
            KindTag::Letters => Kind::Letters,
            KindTag::Other => Kind::Other(char::from_u32(self.payload).unwrap_or('\0')),
            KindTag::Space => Kind::Space,
            KindTag::Newline => Kind::Newline,
            KindTag::Par => Kind::Par,
            KindTag::Comment => Kind::Comment,
            KindTag::Open => Kind::Open,
            KindTag::Close => Kind::Close,
            KindTag::Dollar => Kind::Dollar,
            KindTag::Tab => Kind::Tab,
            KindTag::Param => Kind::Param(self.payload as u8),
            KindTag::Sup => Kind::Sup,
            KindTag::Sub => Kind::Sub,
            KindTag::Tilde => Kind::Tilde,
            KindTag::Verb => Kind::Verb {
                trim_start: self.payload as u8,
                trim_end: (self.payload >> 8) as u8,
            },
            KindTag::InlineCode => Kind::InlineCode(self.payload),
            KindTag::Verbatim => Kind::Verbatim,
            KindTag::TextRun => Kind::Letters,
        }
    }

    #[inline]
    pub fn set_kind(&mut self, kind: Kind) {
        let (tag, payload) = kind.encode();
        self.tag = tag;
        self.payload = payload;
    }

    /// Makes this token a group word such as `\begingroup`. The parser reads
    /// it as an open or a close. A macro definition or argument reads it as
    /// one word.
    #[inline]
    pub fn set_group_word(&mut self, open: bool) {
        self.tag = if open { KindTag::Open } else { KindTag::Close };
        self.payload = GROUP_WORD;
    }

    /// True for a group word such as `\begingroup` or `\egroup`.
    #[inline]
    pub fn is_group_word(&self) -> bool {
        matches!(self.tag, KindTag::Open | KindTag::Close) && self.payload == GROUP_WORD
    }

    /// The kind of the token as a macro definition or a macro argument reads
    /// it. There, a group word is a word, and only a `{` or a `}` is a brace.
    #[inline]
    pub fn literal_kind(&self) -> Kind {
        if self.is_group_word() {
            Kind::Word
        } else {
            self.kind()
        }
    }

    /// The tag of [`Tok::literal_kind`].
    #[inline]
    pub fn literal_tag(&self) -> KindTag {
        if self.is_group_word() {
            KindTag::Word
        } else {
            self.tag
        }
    }

    #[inline]
    pub fn text<'a>(&self, input: &'a str, pool: &'a TextPool) -> &'a str {
        pool.resolve(input, self.span)
    }

    #[inline]
    pub fn word<'a>(&self, input: &'a str, pool: &'a TextPool) -> Option<&'a str> {
        if self.tag == KindTag::Word {
            let text = pool.resolve(input, self.span);
            Some(text.strip_prefix('\\').unwrap_or(text))
        } else {
            None
        }
    }

    #[inline]
    pub fn is_word(&self, name: &str, input: &str, pool: &TextPool) -> bool {
        if self.tag != KindTag::Word || self.span.len() != name.len() + 1 {
            return false;
        }
        let text = pool.resolve(input, self.span);
        text.as_bytes().first() == Some(&b'\\') && text.at(1..) == name
    }

    #[inline]
    pub fn verb_body<'a>(&self, input: &'a str, pool: &'a TextPool) -> &'a str {
        let text = pool.resolve(input, self.span);
        if let Kind::Verb {
            trim_start,
            trim_end,
        } = self.kind()
        {
            text.at(trim_start as usize..text.len() - trim_end as usize)
        } else {
            text
        }
    }
}
