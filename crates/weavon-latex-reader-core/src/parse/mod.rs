//! Hot parser state, token stream, argument helpers, and inline loop.

pub mod arguments;
pub mod inline_content;
pub mod known_words;
pub mod options;
pub mod raw_fast;
pub mod sections;
pub mod stream;

pub use arguments::{
    name_in, name_in_cow, parameter_count, skip_option_gap, tokens_text_in, without_comments,
};
pub use inline_content::{
    URL_ESCAPES, is_declaration, letter_symbol, push_extracting_spaces_from, unescape,
};
pub use known_words::is_maybe_known_word;
pub use options::option_end;
pub use raw_fast::{code_inlines_into, is_option_space};
pub use sections::{FloatKey, FloatKind, SectionCounter, SectionUnit, Sectioning};
pub use stream::{GroupDepths, Rounds, after_document, match_environments, match_groups};
use weavon_ast::slicing::SliceExt as _;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use weavon_ast::{Attr, Block, Format, Inline, MathType, Meta, QuoteType, Text};
use weavon_core::shared::{IdentifierSet, nfc};
use weavon_core::{Context, Extension, Extensions, LogMessage, SourcePos};

use crate::FieldOptions;
use crate::inlines::Inlines;
use crate::scope::Scoped;
use crate::tokens::{Kind, KindTag, MAX_SPAN_BYTES, SpanLimit, TextPool, Tok, tokenize};

/// The expansion depth at which Weavon stops a macro as a loop.
/// The deepest macro expansion chain Pandoc 3.14 permits before reporting a loop.
pub const MAX_EXPANSION_DEPTH: u32 = 20;
/// The longest optional argument of `\cites` that the lookahead accepts.
pub const MAX_OPTION_TOKENS: usize = 256;
/// Macro expansion token budget per input token.
pub const EXPANDED_PER_INPUT_TOKEN: usize = 20;
/// Step budget per token.
pub const ROUNDS_PER_TOKEN: usize = 64;
/// Base step budget.
pub const BASE_ROUNDS: usize = 100_000;
/// Copy budget per token.
pub const COPIES_PER_TOKEN: usize = 1;
/// Base copy budget.
pub const BASE_COPIES: usize = 50_000;
/// Budget per input token for the scans of [`Parser::group_close_in_expansion`].
pub const EXPANSION_SCANS_PER_TOKEN: usize = 16;
/// Base budget for the scans of [`Parser::group_close_in_expansion`].
pub const BASE_EXPANSION_SCANS: usize = 1 << 20;

/// Why the parser stopped before the end of the input.
#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    /// The input is nested deeper than the limit of the context.
    TooDeep,
    /// The input or cumulative included/pool text exceeds the size limit.
    InputLimit,
    /// A token that the grammar does not permit. The text is the message.
    Unexpected(Text),
    /// A nested document ends the enclosing list or table.
    NestedDocument,
    /// The table exceeds the configured cell limit.
    TableLimit,
    /// A macro expands without an end. The text is the macro name.
    Loop(Text),
    /// A parser loop made no progress, or the parser used its step budget.
    /// Both are defects of the reader. The text is the message.
    Stuck(Text),
}

impl From<SpanLimit> for Stop {
    fn from(_: SpanLimit) -> Self {
        Self::InputLimit
    }
}

/// Parser result alias.
pub type R<T> = Result<T, Stop>;

/// Marker format for deferred footnotes.
pub const FOOTNOTE_MARK: &str = "\0latex-footnote-mark";

/// Non-breaking space.
pub const NBSP: &str = "\u{a0}";

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    /// In tests: true makes each cache and index give way to its plain
    /// scan, so that a test can compare both.
    pub static PLAIN_SCANS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// True when the caches must give way to the plain scans (tests only).
pub fn plain_scans() -> bool {
    #[cfg(any(test, feature = "test-hooks"))]
    {
        PLAIN_SCANS.with(std::cell::Cell::get)
    }
    #[cfg(not(any(test, feature = "test-hooks")))]
    {
        false
    }
}

/// Where a sequence of blocks ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum End<'a> {
    Input,
    Close,
    Environment(&'a str),
    Item(&'a str),
}

/// Where a sequence of inlines ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Until {
    /// At the `}` of the group.
    Close,
    /// At the end of a required inline argument.
    Argument,
    /// At a paragraph break or at the start of a block.
    Paragraph,
    /// At the closing quotation mark.
    Quote(QuoteType),
    /// At the `]` of an optional argument.
    Bracket,
}

/// The text of the tokens read since each open recording started. The
/// recordings share one log, so a token is copied once however many are open.
#[derive(Debug, Default)]
pub struct Recorders {
    log: Text,
    /// The start in `log` and the prefix of each open recording.
    open: Vec<(usize, Text)>,
}

/// True when `text` ends with a control word such as `\alpha`. As Pandoc
/// joins tokens, a space comes between such a word and a letter after it.
fn ends_with_control_word(text: &str) -> bool {
    if !text.ends_with(char::is_alphabetic) {
        return false;
    }
    let before = text.trim_end_matches(|ch: char| ch.is_alphabetic() || ch == '@');
    (before.len() - before.trim_end_matches('\\').len()) % 2 == 1
}

/// The state of [`Recorders`] that [`Recorders::truncate`] goes back to.
#[derive(Clone, Copy, Debug)]
pub struct RecordMark {
    open: usize,
    len: usize,
}

impl Recorders {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.open.is_empty()
    }

    /// Adds `text` to every open recording.
    #[inline]
    pub fn push_str(&mut self, text: &str) {
        if !self.open.is_empty() {
            self.log.push_str(text);
        }
    }

    /// Adds the text of one token to every open recording. As Pandoc joins
    /// tokens, a space comes between a control word and a letter after it.
    /// A recording that holds no token yet ends with its prefix, so it gets
    /// the space from its prefix and not from the log.
    pub fn push_token(&mut self, text: &str) {
        if self.open.is_empty() {
            return;
        }
        if text.starts_with(char::is_alphabetic) {
            let len = self.log.len();
            let spaced = ends_with_control_word(&self.log);
            if spaced {
                self.log.push(' ');
            }
            let empty = self.open.iter_mut().rev();
            for (start, prefix) in empty.take_while(|(start, _)| *start == len) {
                match (spaced, ends_with_control_word(prefix)) {
                    (true, false) => *start += 1,
                    (false, true) => prefix.push(' '),
                    _ => {}
                }
            }
        }
        self.log.push_str(text);
    }

    pub fn mark(&self) -> RecordMark {
        RecordMark {
            open: self.open.len(),
            len: self.log.len(),
        }
    }

    /// Drops the recordings and the text added since `mark`.
    pub fn truncate(&mut self, mark: RecordMark) {
        self.open.truncate(mark.open);
        self.log.truncate(mark.len);
    }

    /// Drops the newest open recording without building its text.
    pub fn discard(&mut self) {
        self.open.pop();
        if self.open.is_empty() {
            self.log.clear();
        }
    }

    fn start(&mut self, prefix: &str) {
        self.open
            .push((self.log.len(), weavon_core::shared::text_from(prefix)));
    }

    fn stop(&mut self) -> Text {
        let Some((start, mut text)) = self.open.pop() else {
            return Text::default();
        };
        text.push_str(self.log.get(start..).unwrap_or_default());
        if self.open.is_empty() {
            self.log.clear();
        }
        text
    }
}

/// The body of an environment, from the token after `\begin{NAME}`.
/// Pandoc reads an environment as raw TeX when its body fails before the
/// first element of the body is complete. An option or a space is such an
/// element. A failure after it stops the document.
#[derive(Clone, Copy, Debug)]
pub struct Body {
    /// The count of consumed tokens at the start of the body.
    pub bumps: usize,
    /// The nesting depth of the rules that read the body.
    pub depth: usize,
    /// True when an element of the body is complete.
    pub committed: bool,
}

/// The chosen branch of a conditional of the input: the tokens from its key
/// up to `end`, at the expansion depth `depth`.
#[derive(Clone, Copy, Debug)]
pub struct Branch {
    pub end: usize,
    pub depth: u32,
    /// The key of the branch that holds this branch.
    pub parent: Option<usize>,
}

/// Position of a matching `\else` or `\fi` in the source token stream.
#[derive(Clone, Copy, Debug)]
pub struct CondMark {
    pub index: usize,
    /// When the marker occurred inside a `\verb|...|` token, the byte offset
    /// inside that token's text immediately after the keyword.
    pub verb_tail: Option<usize>,
}

/// The state of a figure or a table environment.
#[derive(Debug, Default)]
pub struct Float {
    pub caption: Option<(Option<Vec<Inline>>, Vec<Inline>)>,
    pub label: Option<Text>,
    pub is_figure: bool,
}

impl Float {
    pub fn figure() -> Self {
        Self {
            is_figure: true,
            ..Self::default()
        }
    }
}

/// Lazy source origin for expanded or re-tokenized pending tokens.
#[derive(Clone, Copy)]
pub enum Origin {
    Token(Tok),
    Pos(u32, u32),
    /// Tokens with their own positions, such as the tokens of an included
    /// file or of the body of an environment.
    Included,
}

/// LaTeX xparse signature data types (methods live in cold `weavon-latex-reader`).
#[derive(Debug, Clone)]
pub struct Signature(pub Vec<Parameter>);

#[derive(Debug, Clone)]
pub struct Parameter {
    pub kind: ParameterKind,
    pub long: bool,
    pub adjacent: bool,
    pub processors: Vec<Processor>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenPattern {
    Kind(Kind),
    Word(Text),
    Letters(Text),
}

#[derive(Debug, Clone)]
pub enum ParameterKind {
    Mandatory,
    Delimited(TokenPattern, TokenPattern, Option<Vec<Tok>>),
    Test(TokenPattern),
    Verbatim,
    Body(bool),
    Embellishments(Vec<(TokenPattern, Option<Vec<Tok>>)>),
}

#[derive(Debug, Clone)]
pub enum Processor {
    Trim,
    Reverse,
    Split(TokenPattern, Option<usize>),
}

/// Macro definition data types.
#[derive(Debug, Clone)]
pub struct Macro {
    pub parameters: usize,
    pub default: Option<Vec<Tok>>,
    pub signature: Option<Arc<Signature>>,
    pub body: Arc<[Tok]>,
    pub delimiters: Option<Arc<Delimiters>>,
    /// True when a `\usepackage` file defined the macro.
    pub from_package: bool,
}

#[derive(Debug, Clone)]
pub struct Delimiters {
    pub id: usize,
    pub chunks: Vec<Delimiter>,
}

#[derive(Debug, Clone)]
pub struct Delimiter {
    pub tokens: Vec<Tok>,
    keys: Vec<DelimiterKey>,
    pub prefix: Vec<usize>,
}

/// A token of a delimiter as it matches the input. A word of letters
/// matches only the same whole word. Each other token matches by its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
enum DelimiterKey {
    Word(Text),
    Kind(Kind),
}

impl DelimiterKey {
    fn matches(&self, kind: Kind, text: &str) -> bool {
        match self {
            Self::Word(word) => kind == Kind::Letters && word == text,
            Self::Kind(want) => *want == kind,
        }
    }
}

impl Delimiter {
    pub fn new(tokens: Vec<Tok>, text_of: impl Fn(&Tok) -> Text) -> Self {
        let keys: Vec<DelimiterKey> = tokens
            .iter()
            .map(|tok| match tok.literal_kind() {
                Kind::Letters => DelimiterKey::Word(text_of(tok)),
                kind => DelimiterKey::Kind(kind),
            })
            .collect();
        let mut prefix = vec![0; keys.len()];
        let mut length = 0;
        for index in 1..keys.len() {
            while length > 0 && keys[length] != keys[index] {
                length = prefix[length - 1];
            }
            if keys[length] == keys[index] {
                length += 1;
            }
            *prefix.at_mut(index) = length;
        }
        Self {
            tokens,
            keys,
            prefix,
        }
    }

    /// True when the input token of `kind` and `text` is the delimiter
    /// token at `index`.
    pub fn matches(&self, index: usize, kind: Kind, text: &str) -> bool {
        self.keys.at(index).matches(kind, text)
    }

    pub fn advance(&self, mut length: usize, kind: Kind, text: &str) -> usize {
        while length > 0 && !self.matches(length, kind, text) {
            length = self.prefix.copy_at(length - 1);
        }
        length + usize::from(self.matches(length, kind, text))
    }
}

/// Macros and environment macros carried between parsers (`raw::Macros`).
#[derive(Debug, Default)]
pub struct MacroState {
    pub macros: Scoped<Macro>,
    pub environments: Scoped<EnvironmentMacro>,
    pub pool: TextPool,
}

impl MacroState {
    pub fn is_empty(&self) -> bool {
        self.macros.is_empty() && self.environments.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct EnvironmentMacro {
    pub parameters: usize,
    pub default: Option<Vec<Tok>>,
    pub signature: Option<Arc<Signature>>,
    pub begin: Vec<Tok>,
    pub end: Vec<Tok>,
}

/// Theorem style and definition state (methods live in cold `weavon-latex-reader`).
#[derive(Clone, Copy, Default)]
pub enum TheoremStyle {
    #[default]
    Plain,
    Definition,
    Remark,
}

#[derive(Clone)]
pub struct TheoremDefinition {
    pub title: Arc<[Tok]>,
    pub counter: Text,
    pub style: TheoremStyle,
}

#[derive(Default)]
pub struct Theorems {
    pub style: TheoremStyle,
    pub definitions: HashMap<Text, TheoremDefinition>,
    pub counters: HashMap<(u64, Text), u64>,
}

impl Theorems {
    pub fn contains(&self, name: &str) -> bool {
        self.definitions.contains_key(name)
    }
}

/// Translation tables loaded per language tag.
pub type TranslationTables = HashMap<&'static str, BTreeMap<Text, Text>>;

/// Static function-pointer hooks into cold modules compiled at `opt-level = "z"`.
pub struct ColdHooks {
    pub expand_slow: for<'a, 'c> fn(&mut Parser<'a, 'c>) -> R<()>,
    pub expand_tokens: for<'a, 'c> fn(&mut Parser<'a, 'c>, Vec<Tok>) -> R<Vec<Tok>>,
    pub check_argument_slow: for<'a, 'c> fn(&Parser<'a, 'c>, &str, usize) -> R<()>,
    pub command: for<'a, 'c> fn(&mut Parser<'a, 'c>, &str, &str, u32, &mut Inlines, Until) -> R<()>,
    pub definition: for<'a, 'c> fn(&mut Parser<'a, 'c>, &str, Origin) -> R<()>,
    pub is_active_definition: for<'a, 'c> fn(&Parser<'a, 'c>, &str) -> bool,
    pub field_definition_name: for<'a, 'c> fn(&Parser<'a, 'c>) -> Option<Text>,
    pub consume_field_definition: for<'a, 'c> fn(&mut Parser<'a, 'c>, &str) -> R<()>,
    pub group_holds_block: for<'a, 'c> fn(&Parser<'a, 'c>) -> bool,
    pub color_holds_block: for<'a, 'c> fn(&Parser<'a, 'c>) -> bool,
    pub raw_inline_suffix: for<'a, 'c> fn(&mut Parser<'a, 'c>) -> R<()>,
    pub expands_raw_token: for<'a, 'c> fn(&Parser<'a, 'c>, &Tok) -> bool,
    pub is_inline_environment: fn(&str) -> bool,
    pub is_latex_block_only: fn(&str) -> bool,
    pub block_command: for<'a, 'c> fn(&mut Parser<'a, 'c>, &str, &mut Vec<Block>) -> R<bool>,
    pub raw_block_command: for<'a, 'c> fn(&mut Parser<'a, 'c>, &mut Vec<Block>) -> R<bool>,
    pub begin_environment:
        for<'a, 'c> fn(&mut Parser<'a, 'c>, &str, &mut Vec<Block>, bool) -> R<bool>,
}

/// Returns `true` if a control word starting with `(b0, b1)` (with length >= 5)
/// can match any built-in expandable command in `expand_slow`.
#[inline(always)]
pub fn is_builtin_expandable_prefix(b0: u8, b1: u8) -> bool {
    matches!(
        (b0, b1),
        (b'b', b'g')
            | (b'e', b'g' | b'x')
            | (b'x', b's')
            | (b'i', b'f' | b'n')
            | (b'n', b'e')
            | (b't', b'o')
            | (b'd', b'i')
            | (b'f', b'p')
            | (b's', b'k')
            | (b'B', b'o')
            | (b'E', b'x')
            | (b'I', b'f')
            | (b'P', b'r')
            | (b'S', b'h')
            | (b'U', b's')
    )
}

#[inline]
pub fn is_stream_noop(name: &str) -> bool {
    matches!(name, "xspace" | "expandafter")
}

pub struct Parser<'a, 'c> {
    pub cold: &'static ColdHooks,
    pub tokens: Vec<Tok>,
    pub position: usize,
    pub pending: Vec<Tok>,
    pub pending_origins: Vec<(usize, Origin)>,
    pub last_origin: Option<Origin>,
    pub expansion_call: Option<(Tok, Origin, bool)>,
    /// The expansion depth of the last consumed token.
    pub last_depth: u16,
    pub after_newcommand_at: Option<usize>,
    pub block_start: bool,
    pub overlay_end: usize,
    /// The spaces between a control word and the overlay after it.
    pub overlay_spaces: Text,
    /// For each group word of the paragraph that Pandoc first tries to read
    /// as a group, the messages of the word itself. A message hold of the
    /// context collects the messages after it.
    pub group_trials: Vec<Vec<LogMessage>>,
    pub fi_profile: Vec<(i64, i64)>,
    pub profile_valid: usize,
    pub macros: Scoped<Macro>,
    pub environments: Scoped<EnvironmentMacro>,
    pub group_level: u32,
    pub global: bool,
    pub code_text: usize,
    pub math_mode: Option<bool>,
    pub extensions: Extensions,
    pub native_features: bool,
    pub depth: usize,
    pub max_depth: usize,
    pub expanded: usize,
    pub max_expanded: usize,
    pub budget_spent: std::cell::Cell<bool>,
    pub recorders: Recorders,
    pub floats: Vec<Float>,
    pub level_offset: i64,
    pub identifiers: IdentifierSet,
    pub sections: SectionCounter,
    pub section_numbers: Vec<(Text, Text)>,
    pub has_section_refs: bool,
    pub theorems: Theorems,
    pub float_counts: HashMap<FloatKey, u64>,
    pub note_count: u64,
    pub active_note: Option<u64>,
    pub footnote_marks: HashMap<Text, usize>,
    pub footnote_text: Vec<Option<Vec<weavon_ast::Block>>>,
    pub meta: Meta,
    pub context: &'c mut Context,
    pub finished: bool,
    pub input: &'a str,
    pub spans: Option<weavon_core::SpanRecorder>,
    pub source_end: usize,
    pub pool: TextPool,
    pub max_input_bytes: usize,
    pub included_bytes: usize,
    pub line_offsets: std::cell::OnceCell<Vec<usize>>,
    pub input_is_ascii: bool,
    pub last_line_idx: std::cell::Cell<usize>,
    pub line_cursor: std::cell::Cell<(usize, u32, usize)>,
    pub inline_bufs: Vec<Vec<Inline>>,
    pub bumps: usize,
    pub unread: usize,
    pub rounds: usize,
    pub input_tokens: usize,
    pub has_text_runs: bool,
    pub source_name: Text,
    pub copies: usize,
    pub copied: usize,
    pub failed_tables: HashSet<(u32, u32)>,
    pub closed_begins: std::cell::OnceCell<HashSet<usize>>,
    pub group_ends: std::cell::OnceCell<HashMap<usize, usize>>,
    /// The [`GroupDepths`] of the input tokens.
    pub group_depths: std::cell::OnceCell<GroupDepths>,
    /// The `option_ends` of the input tokens.
    pub option_ends: std::cell::OnceCell<Vec<u32>>,
    /// For each input token, the index of the next token that starts a block.
    pub next_block_tokens: std::cell::OnceCell<Vec<u32>>,
    pub failed_arguments: Option<(usize, usize, usize)>,
    pub failed_delimiters: HashMap<(usize, bool), (usize, usize)>,
    pub next_delimiter_id: usize,
    pub restricted_inlines: bool,
    pub field: Option<FieldOptions>,
    pub cell_copies: usize,
    pub top_depth: usize,
    pub in_preamble: bool,
    /// The end of the package file that the parser reads, or `None` outside
    /// a package file. An error at the end of a package file names it.
    pub package_end: Option<SourcePos>,
    pub file_contents: HashMap<Text, Text>,
    pub flags: Scoped<bool>,
    pub toggles: Scoped<bool>,
    pub conditionals: std::cell::OnceCell<HashMap<usize, (Option<CondMark>, CondMark)>>,
    pub skips: HashMap<usize, usize>,
    /// The chosen branches of the conditionals of the input, by the index of
    /// their first token. See [`Parser::next_depth`].
    pub branches: std::collections::BTreeMap<usize, Branch>,
    /// The start of the body of the innermost environment. See [`Body`].
    pub body: Option<Body>,
    pub quote_kinds: Vec<QuoteType>,
    pub titlecase_exclusions: HashSet<Text>,
    pub case_depth: usize,
    pub translation_tables: TranslationTables,
    pub scanned: std::cell::Cell<usize>,
    /// The tokens that [`Parser::group_close_in_expansion`] read so far.
    pub expansion_scans: std::cell::Cell<usize>,
}

impl<'a, 'c> Parser<'a, 'c> {
    pub fn new(
        input: &'a str,
        extensions: Extensions,
        context: &'c mut Context,
        cold: &'static ColdHooks,
    ) -> R<Self> {
        let max_input_bytes = usize::try_from(context.limits.max_input_size)
            .unwrap_or(usize::MAX)
            .min(MAX_SPAN_BYTES);
        if input.len() > max_input_bytes {
            return Err(Stop::InputLimit);
        }
        let mut pool = TextPool::with_max_bytes(max_input_bytes);
        let tokenized = tokenize(
            input,
            &mut pool,
            extensions.contains(Extension::LiterateHaskell),
        )?;
        let level_offset = if tokenized.has_part {
            2
        } else if tokenized.has_chapter {
            1
        } else {
            0
        };
        let tokens = tokenized.tokens;
        Ok(Parser {
            cold,
            spans: context.span_recorder(),
            source_end: 0,
            input_tokens: tokenized.logical_tokens,
            has_text_runs: tokenized.has_text_runs,
            tokens,
            position: 0,
            pending: Vec::new(),
            pending_origins: Vec::new(),
            last_origin: None,
            expansion_call: None,
            last_depth: 0,
            after_newcommand_at: None,
            block_start: false,
            overlay_end: usize::MAX,
            overlay_spaces: Text::default(),
            group_trials: Vec::new(),
            fi_profile: Vec::new(),
            profile_valid: 0,
            macros: Scoped::default(),
            environments: Scoped::default(),
            group_level: 0,
            global: false,
            code_text: 0,
            math_mode: None,
            extensions,
            native_features: false,
            depth: 0,
            max_depth: context.limits.max_nesting_depth,
            expanded: 0,
            max_expanded: context.limits.max_macro_expansions,
            budget_spent: std::cell::Cell::new(false),
            recorders: Recorders::default(),
            floats: Vec::new(),
            level_offset,
            identifiers: IdentifierSet::new(),
            sections: SectionCounter::default(),
            section_numbers: Vec::new(),
            has_section_refs: false,
            theorems: Theorems::default(),
            float_counts: HashMap::new(),
            note_count: 0,
            active_note: None,
            footnote_marks: HashMap::new(),
            footnote_text: Vec::new(),
            meta: Meta::default(),
            context,
            finished: false,
            input,
            pool,
            max_input_bytes,
            included_bytes: 0,
            line_offsets: std::cell::OnceCell::new(),
            input_is_ascii: tokenized.input_is_ascii,
            last_line_idx: std::cell::Cell::new(0),
            line_cursor: std::cell::Cell::new((0, 1, 0)),
            inline_bufs: Vec::new(),
            bumps: 0,
            unread: 0,
            rounds: 0,
            source_name: Text::default(),
            copies: 0,
            copied: 0,
            failed_tables: HashSet::new(),
            closed_begins: std::cell::OnceCell::new(),
            group_ends: std::cell::OnceCell::new(),
            group_depths: std::cell::OnceCell::new(),
            option_ends: std::cell::OnceCell::new(),
            next_block_tokens: std::cell::OnceCell::new(),
            failed_arguments: None,
            failed_delimiters: HashMap::new(),
            next_delimiter_id: 0,
            restricted_inlines: false,
            field: None,
            cell_copies: 0,
            top_depth: 0,
            in_preamble: false,
            package_end: None,
            file_contents: HashMap::new(),
            scanned: std::cell::Cell::new(0),
            expansion_scans: std::cell::Cell::new(0),
            quote_kinds: Vec::new(),
            titlecase_exclusions: HashSet::new(),
            case_depth: 0,
            translation_tables: TranslationTables::new(),
            flags: Scoped::default(),
            toggles: Scoped::default(),
            skips: HashMap::new(),
            branches: std::collections::BTreeMap::new(),
            body: None,
            conditionals: std::cell::OnceCell::new(),
        })
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub fn pool_arena_len(&self) -> usize {
        self.pool.arena_len()
    }

    #[inline]
    pub fn take_inlines(&mut self) -> Inlines {
        Inlines(
            self.inline_bufs
                .pop()
                .unwrap_or_else(|| Vec::with_capacity(32)),
        )
    }

    #[inline]
    pub fn recycle_inlines(&mut self, mut inlines: Inlines) {
        inlines.0.clear();
        if inlines.0.capacity() >= 16 && self.inline_bufs.len() < 32 {
            self.inline_bufs.push(inlines.0);
        }
    }

    #[inline]
    pub fn finish_inlines(&mut self, mut inlines: Inlines) -> Vec<Inline> {
        let exact = inlines.drain_exact();
        self.recycle_inlines(inlines);
        exact
    }

    #[inline]
    pub fn finish_inlines_trimmed(&mut self, mut inlines: Inlines) -> Vec<Inline> {
        let exact = inlines.drain_trimmed_exact();
        self.recycle_inlines(inlines);
        exact
    }

    #[inline]
    pub fn start_record(&mut self) {
        self.recorders.start("");
    }

    #[inline]
    pub fn start_record_with(&mut self, prefix: &str) {
        self.recorders.start(prefix);
    }

    #[inline]
    pub fn stop_record(&mut self) -> Text {
        self.recorders.stop()
    }

    #[inline]
    pub fn raw_tex(&self) -> bool {
        self.extensions.contains(Extension::RawTex)
    }

    pub fn source_start(&self) -> Option<usize> {
        self.spans.as_ref()?;
        let tok = self.peek_raw()?;
        (tok.depth == 0 && tok.span.is_source()).then(|| tok.span.byte_start())
    }

    pub fn record_span(&mut self, kind: weavon_core::NodeKind, start: usize) {
        let next = self
            .tokens
            .get(self.raw_position())
            .filter(|tok| tok.span.is_source() && tok.span.byte_start() >= start)
            .map_or(self.source_end.max(start), |tok| tok.span.byte_start());
        let end = if self.pending.is_empty() {
            next
        } else {
            self.source_end.max(start)
        };
        let Some(text) = self.input.get(start..end) else {
            return;
        };
        let end = start + text.trim_end().len();
        if let (Some(recorder), Some(span)) = (
            self.spans.as_mut(),
            weavon_core::SourceSpan::from_range(start..end),
        ) {
            recorder.record(kind, span);
        }
    }

    pub fn unexpected_word(&self) -> Stop {
        self.peek_raw()
            .map_or(Stop::Unexpected(Text::default()), |tok| {
                let spelling = self.diagnostic_spelling(tok, self.scan().nth(1));
                self.error_at(tok, &weavon_ast::join_text!("unexpected ", spelling))
            })
    }

    pub fn diagnostic_spelling(&self, tok: &Tok, next: Option<&Tok>) -> Text {
        let raw_text = self.tok_text(tok);
        let text = if tok.tag() == KindTag::TextRun {
            raw_text.split(' ').next().unwrap_or(raw_text)
        } else {
            raw_text
        };
        match tok.kind() {
            Kind::Par | Kind::Newline if text.starts_with('\n') => "\n".into(),
            Kind::Word | Kind::Par => match next.filter(|next| next.tag() == KindTag::Space) {
                Some(space) => {
                    let mut out = weavon_core::shared::text_from(text);
                    out.push_str(self.tok_text(space));
                    out
                }
                None => weavon_core::shared::text_from(text),
            },
            _ => weavon_core::shared::text_from(text),
        }
    }

    pub fn environment_name_ahead_cow(&self) -> Option<std::borrow::Cow<'a, str>> {
        if !self.finished
            && self.pending.is_empty()
            && self.skips.is_empty()
            && let Some([open, letters, close]) =
                self.tokens.get(self.position + 1..self.position + 4)
            && open.tag() == KindTag::Open
            && letters.tag() == KindTag::Letters
            && letters.span.is_source()
            && close.tag() == KindTag::Close
        {
            let s = letters.span.byte_start();
            return Some(std::borrow::Cow::Borrowed(
                self.input.at(s..s + letters.span.len()),
            ));
        }
        name_in_cow(self.ahead().skip(1).take(64), self.input, &self.pool)
    }

    pub fn environment_name_ahead(&self) -> Option<Text> {
        self.environment_name_ahead_cow()
            .map(|name| weavon_core::shared::text_from(&name))
    }

    pub fn environment_name_ahead_of_argument(&self) -> Option<std::borrow::Cow<'a, str>> {
        name_in_cow(self.ahead().take(64), self.input, &self.pool)
    }

    #[inline]
    pub fn word_bytes_cannot_expand(&self, bytes: &[u8]) -> bool {
        if !self.flags.is_empty() {
            return false;
        }
        if bytes.len() < 2 || bytes[0] != b'\\' {
            return false;
        }
        let w = bytes.at(1..);
        let b0 = w.copy_at(0);
        if !self.macros.is_empty() && self.macros.may_contain_byte(b0) {
            return false;
        }
        if !self.environments.is_empty() && matches!(b0, b'b' | b'e') {
            return false;
        }
        w.len() < 5 || !is_builtin_expandable_prefix(b0, w[1])
    }

    #[inline]
    fn word_cannot_expand(&self, tok: &Tok) -> bool {
        self.word_bytes_cannot_expand(tok.text(self.input, &self.pool).as_bytes())
    }

    #[inline]
    pub fn expand(&mut self) -> R<()> {
        let Some(tok) = self.peek_raw() else {
            return Ok(());
        };
        if tok.frozen {
            return Ok(());
        }
        match tok.tag() {
            KindTag::Word => {
                if self.word_cannot_expand(tok) {
                    return Ok(());
                }
                (self.cold.expand_slow)(self)
            }
            KindTag::Symbol
                if !self.macros.is_empty() && self.extensions.contains(Extension::LatexMacros) =>
            {
                let p = tok.raw_payload();
                let b = if p < 128 { p as u8 } else { 127 };
                if self.macros.may_contain_byte(b) {
                    (self.cold.expand_slow)(self)
                } else {
                    Ok(())
                }
            }
            _ => Ok(()),
        }
    }
}
