//! A port of `Skylighting.Tokenizer` from skylighting-core 0.15: it splits
//! code into typed tokens with the rules of a KDE syntax definition.
//!
//! The tokenizer works line by line, with a stack of contexts. In each step
//! it tries the rules of the top context at the current position. A rule that
//! fails leaves no trace: the line state goes back to its value before the
//! attempt. The context stack changes only after a rule has matched, so the
//! state that a failed attempt can change is the scalar line state.

#[cfg(any(test, feature = "test-hooks"))]
use std::collections::HashMap;
use std::time::Instant;

use crate::regex;
/// Trait implemented by `weavon_highlight::Registry` so the hot tokenizer
/// can resolve cross-syntax contexts without depending on the cold registry crate.
pub trait SyntaxLookup {
    /// Looks up a syntax definition by full name.
    fn get(&self, name: &str) -> Option<&Syntax>;
}
pub use crate::regex::RegexHooks;
use crate::syntax::{Context, ContextName, ContextSwitch, Syntax};
use crate::token::{SourceLine, Token, TokenType};

mod fast_tokens;
mod frames;
mod matchers;
mod rule_index;
mod rules;
mod static_prefix;

use frames::{AddressMap, Captures, Frame, FrameStack};
pub use static_prefix::Prefix2;

/// The limit of steps without progress (skylighting `loopLimit`). After it,
/// the rest of the line gets the attribute of the current context.
const LOOP_LIMIT: usize = 1024;

/// The deepest nesting of rule attempts through child rules and
/// `IncludeRules`, if `max_depth` is not smaller. A deeper attempt is an
/// error.
pub const MAX_RULE_DEPTH: usize = 32;

/// The regular expression work budget of a line, per byte of the line, in
/// matcher steps. It keeps the regular expression work of a line linear in
/// the line length, also for a pattern that scans the rest of the line at
/// each position. When the budget of a line is used up, `RegExpr` rules do
/// not match for the rest of that line.
pub const REGEX_STEPS_PER_BYTE: usize = 1_500;

/// The largest number of rule attempts for one token. Includes that fan out
/// in a bad definition could otherwise take exponential time. Above the
/// limit, tokenization stops with an error.
pub const MAX_RULE_ATTEMPTS: usize = 100_000;

/// Highlights `text` with `syntax`. `registry` supplies the contexts of
/// other syntaxes for context switches and `IncludeRules`. `max_depth` is
/// the largest size of the context stack; a deeper push is an error.
///
/// ```ignore
/// use weavon_highlight::{Registry, highlight};
/// let registry = Registry::embedded();
/// let Some(rust) = registry.lookup("rust") else { return };
/// let lines = highlight(registry, rust, "let x = 1; // note\nx\n", 64);
/// let texts: Option<Vec<String>> = lines
///     .ok()
///     .map(|ls| ls.iter().map(|l| l.iter().map(|t| t.1.as_str()).collect()).collect());
/// assert_eq!(texts, Some(vec!["let x = 1; // note".to_string(), "x".to_string()]));
/// ```
///
/// # Errors
///
/// Returns the error text of skylighting, for example for a context switch
/// to an unknown context, a regular expression that does not compile, or a
/// context stack deeper than `max_depth`. Pandoc then shows plain code.
pub fn highlight(
    registry: &dyn SyntaxLookup,
    hooks: RegexHooks,
    syntax: &Syntax,
    text: &str,
    max_depth: usize,
) -> Result<Vec<SourceLine>, String> {
    tokenize(registry, hooks, syntax, text, max_depth)
}

/// The number of context targets that [`Tokenizer::target`] keeps in a
/// list.
const LISTED_TARGETS: usize = 16;

/// The switch of a fallthrough without a target.
const POP: &[ContextSwitch] = &[ContextSwitch::Pop];

/// The number of lines between two checks of the deadline of
/// [`highlight_with_deadline`].
const DEADLINE_LINES: usize = 64;

/// The reason that [`highlight_with_deadline`] gives no tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HighlightError {
    /// The error text of skylighting, as [`highlight`] gives it.
    Failed(String),
    /// The deadline passed before the highlighter got to the last line.
    DeadlinePassed,
}

impl std::fmt::Display for HighlightError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Failed(message) => f.write_str(message),
            Self::DeadlinePassed => f.write_str("The highlight deadline passed."),
        }
    }
}

impl std::error::Error for HighlightError {}

/// Highlights `text` as [`highlight`] does, and stops when `deadline`
/// passes. The highlighter checks the deadline before the first line and
/// then each 64 lines. `None` is no deadline.
///
/// ```ignore
/// use std::time::Instant;
/// use weavon_highlight::{HighlightError, Registry, highlight_with_deadline};
/// let registry = Registry::embedded();
/// let Some(rust) = registry.lookup("rust") else { return };
/// let late = highlight_with_deadline(registry, rust, "let x;", 64, Some(Instant::now()));
/// assert_eq!(late, Err(HighlightError::DeadlinePassed));
/// assert!(highlight_with_deadline(registry, rust, "let x;", 64, None).is_ok());
/// ```
///
/// # Errors
///
/// Returns [`HighlightError::DeadlinePassed`] when the deadline passes,
/// and otherwise the errors of [`highlight`] as
/// [`HighlightError::Failed`].
pub fn highlight_with_deadline(
    registry: &dyn SyntaxLookup,
    hooks: RegexHooks,
    syntax: &Syntax,
    text: &str,
    max_depth: usize,
    deadline: Option<Instant>,
) -> Result<Vec<SourceLine>, HighlightError> {
    Tokenizer::new(registry, hooks, syntax, text, max_depth)
        .map_err(HighlightError::Failed)?
        .run_until(text, deadline)
}

#[cold]
#[inline(never)]
fn err_too_many_attempts() -> String {
    weavon_ast::join_text!(
        "More than ",
        MAX_RULE_ATTEMPTS,
        " rule attempts at one position"
    )
}

#[cold]
#[inline(never)]
fn err_rule_depth(limit: usize) -> String {
    weavon_ast::join_text!("Child rules or IncludeRules nest deeper than ", limit)
}

/// Reusable scratch state for [`SliceSessionCore::tokenize_slices`], caching
/// resolved context targets and internal buffers across code blocks that share
/// a `Registry`.
pub struct SliceSessionCore<'s> {
    registry: &'s dyn SyntaxLookup,
    hooks: RegexHooks,
    last_syntax: Option<(*const Syntax, &'s Context, Option<&'s Syntax>)>,
    targets: Vec<(*const ContextName, &'s Context)>,
    more_targets: AddressMap<*const ContextName, &'s Context>,
    including: Vec<&'s Context>,
    dead_ends: regex::DeadEnds,
    range_memo: AddressMap<char, (usize, Option<usize>)>,
    stop_masks: Vec<(*const Context, Option<(u128, usize)>)>,
}

impl<'s> SliceSessionCore<'s> {
    /// Creates a new reusable session bound to `registry`.
    pub fn new(registry: &'s dyn SyntaxLookup, hooks: RegexHooks) -> Self {
        Self {
            registry,
            hooks,
            last_syntax: None,
            targets: Vec::new(),
            more_targets: AddressMap::default(),
            including: Vec::new(),
            dead_ends: regex::DeadEnds::default(),
            range_memo: AddressMap::default(),
            stop_masks: Vec::new(),
        }
    }

    /// Calls `emit` with the zero-based line index, token type, and a slice of
    /// `text`, as [`tokenize_slices`] does while reusing cached context targets
    /// and scratch buffers across calls.
    pub fn tokenize_slices<'text>(
        &mut self,
        syntax: &'s Syntax,
        text: &'text str,
        max_depth: usize,
        emit: impl FnMut(usize, TokenType, &'text str),
    ) -> Result<(), String> {
        self.tokenize_slices_counted(syntax, text, max_depth, None, emit)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Calls `emit` with the zero-based line index, token type, and a slice of
    /// `text`, optionally checking `deadline`, and returns the total line count.
    pub fn tokenize_slices_counted<'text>(
        &mut self,
        syntax: &'s Syntax,
        text: &'text str,
        max_depth: usize,
        deadline: Option<Instant>,
        mut emit: impl FnMut(usize, TokenType, &'text str),
    ) -> Result<usize, HighlightError> {
        let syntax_ptr = std::ptr::from_ref(syntax);
        let (start, own) = match self.last_syntax {
            Some((ptr, start, own)) if ptr == syntax_ptr => (start, own),
            _ => {
                let start = lookup_context(syntax, &syntax.starting_context).ok_or_else(|| {
                    HighlightError::Failed("No starting context specified".into())
                })?;
                let own = self
                    .registry
                    .get(&syntax.name)
                    .filter(|own| std::ptr::eq(*own, syntax));
                self.last_syntax = Some((syntax_ptr, start, own));
                (start, own)
            }
        };
        let mut tokenizer =
            Tokenizer::new_resolved(self.registry, self.hooks, start, own, text, max_depth);
        std::mem::swap(&mut tokenizer.targets, &mut self.targets);
        std::mem::swap(&mut tokenizer.more_targets, &mut self.more_targets);
        std::mem::swap(&mut tokenizer.including, &mut self.including);
        std::mem::swap(&mut tokenizer.dead_ends, &mut self.dead_ends);
        std::mem::swap(&mut tokenizer.range_memo, &mut self.range_memo);
        std::mem::swap(&mut tokenizer.stop_masks, &mut self.stop_masks);
        tokenizer.including.clear();
        let result = (|| {
            let mut count = 0usize;
            for (i, line) in lines(text).enumerate() {
                if let Some(deadline) = deadline
                    && i.is_multiple_of(DEADLINE_LINES)
                    && Instant::now() >= deadline
                {
                    return Err(HighlightError::DeadlinePassed);
                }
                count = i + 1;
                let mut pending: Option<Piece> = None;
                let mut flush = |(kind, start, end)| {
                    if let Some(slice) = line.get(start..end) {
                        emit(i, kind, slice);
                    }
                };
                tokenizer
                    .scan_line(line, i + 1, |(kind, start, end)| {
                        if let Some((previous_kind, _, previous_end)) = &mut pending
                            && *previous_kind == kind
                            && *previous_end == start
                        {
                            *previous_end = end;
                        } else if let Some(previous) = pending.replace((kind, start, end)) {
                            flush(previous);
                        }
                    })
                    .map_err(HighlightError::Failed)?;
                if let Some(previous) = pending {
                    flush(previous);
                }
            }
            Ok(count)
        })();
        std::mem::swap(&mut tokenizer.targets, &mut self.targets);
        std::mem::swap(&mut tokenizer.more_targets, &mut self.more_targets);
        std::mem::swap(&mut tokenizer.including, &mut self.including);
        std::mem::swap(&mut tokenizer.dead_ends, &mut self.dead_ends);
        std::mem::swap(&mut tokenizer.range_memo, &mut self.range_memo);
        std::mem::swap(&mut tokenizer.stop_masks, &mut self.stop_masks);
        result
    }
}

/// Calls `emit` with the zero-based line index, token type, and a slice of `text`.
///
/// Empty lines produce no calls. Line feeds are excluded from the slices.
/// A token whose text spans a gap in the input is emitted as separate slices.
/// The tokenizer keeps its context across lines.
///
/// # Errors
///
/// Returns the same error as [`highlight`]. The callback can receive slices
/// before an error occurs.
pub fn tokenize_slices<'text>(
    registry: &dyn SyntaxLookup,
    hooks: RegexHooks,
    syntax: &Syntax,
    text: &'text str,
    max_depth: usize,
    emit: impl FnMut(usize, TokenType, &'text str),
) -> Result<(), String> {
    SliceSessionCore::new(registry, hooks).tokenize_slices(syntax, text, max_depth, emit)
}

/// The crate-internal entry point; see [`highlight`].
pub fn tokenize(
    registry: &dyn SyntaxLookup,
    hooks: RegexHooks,
    syntax: &Syntax,
    text: &str,
    max_depth: usize,
) -> Result<Vec<SourceLine>, String> {
    Tokenizer::new(registry, hooks, syntax, text, max_depth)?.run(text)
}

/// The largest regular expression work of one line of `text`, in matcher
/// steps per byte of the line. The budget tests of the clean-room languages
/// use it, with the context stack limit of the writers (128).
#[cfg(any(test, feature = "test-hooks"))]
pub fn worst_regex_steps_per_byte(
    registry: &dyn SyntaxLookup,
    hooks: RegexHooks,
    syntax: &Syntax,
    text: &str,
) -> Result<usize, String> {
    let mut tk = Tokenizer::new(registry, hooks, syntax, text, 128)?;
    let mut worst = 0;
    for (i, l) in lines(text).enumerate() {
        let before = tk.regex_steps;
        tk.scan_line(l, i + 1, |_| {})?;
        worst = worst.max((tk.regex_steps - before) / (l.len() + 1));
    }
    Ok(worst)
}

/// The lines of a text as `Data.ByteString.lines` gives them: a final
/// newline gives no extra empty line, and `\r` stays in the line.
pub fn lines(text: &str) -> impl Iterator<Item = &str> {
    let body = text.strip_suffix('\n').unwrap_or(text);
    let none = text.is_empty();
    body.split('\n').filter(move |_| !none)
}

/// `Data.Char.isSpace` on one byte of `Data.ByteString.Char8`.
fn is_space_byte(b: u8) -> bool {
    matches!(b, 9..=13 | 32 | 0xa0)
}

/// Haskell `lookupContext`: an empty name means the starting context.
pub fn lookup_context<'s>(syntax: &'s Syntax, name: &str) -> Option<&'s Context> {
    if name.is_empty() {
        if syntax.starting_context.is_empty() {
            None
        } else {
            syntax.context(&syntax.starting_context)
        }
    } else {
        syntax.context(name)
    }
}

/// A token of the current line before `normalize`: the type and the
/// byte range of the text in the line.
pub type Piece = (TokenType, usize, usize);

/// `normalizeHighlighting`: drops empty tokens and joins a token with the
/// directly following tokens of the same type. Each token of the result
/// gets one allocation for its text.
#[cfg(any(test, feature = "test-hooks"))]
pub fn normalize(line: &str, pieces: &[Piece]) -> Vec<Token> {
    normalize_inner(line, pieces)
}
fn normalize_inner(line: &str, pieces: &[Piece]) -> Vec<Token> {
    let mut count = 0;
    join_pieces(pieces, |_, _| count += 1);
    let mut out = Vec::with_capacity(count);
    join_pieces(pieces, |tt, group| {
        let len = group.iter().map(|(_, s, e)| e - s).sum();
        let mut text = String::with_capacity(len);
        for (_, s, e) in group {
            text.push_str(line.get(*s..*e).unwrap_or(""));
        }
        out.push((tt, text));
    });
    out
}

/// Calls `emit` for each token of [`normalize`] with the pieces that make
/// its text, in order.
fn join_pieces(pieces: &[Piece], mut emit: impl FnMut(TokenType, &[Piece])) {
    // The type and the pieces of the last token of the result.
    let mut last: Option<(TokenType, usize, usize)> = None;
    // True when the last token can take more text: the pieces between it
    // and the current one were all of its type.
    let mut open = false;
    for (i, &(tt, start, end)) in pieces.iter().enumerate() {
        match &mut last {
            Some((last_tt, _, to)) if open && *last_tt == tt => *to = i + 1,
            _ if start == end => open = false,
            _ => {
                if let Some((last_tt, from, to)) = last {
                    emit(last_tt, pieces.get(from..to).unwrap_or(&[]));
                }
                last = Some((tt, i, i + 1));
                open = true;
            }
        }
    }
    if let Some((last_tt, from, to)) = last {
        emit(last_tt, pieces.get(from..to).unwrap_or(&[]));
    }
}

/// `Ok(None)` is a failed attempt; `Err` stops tokenization.
type Attempt<T> = Result<Option<T>, String>;

/// A byte range of the current line.
pub type Span = (usize, usize);

#[derive(Clone, Copy)]
struct Cursor {
    byte_pos: usize,
    endline: bool,
    prev_char: char,
    char_column: usize,
    loop_counter: usize,
}

impl Cursor {
    fn new(endline: bool) -> Self {
        Self {
            byte_pos: 0,
            endline,
            prev_char: '\n',
            char_column: 0,
            loop_counter: 0,
        }
    }
}

struct Snapshot<'l> {
    cursor: Cursor,
    line_continuation: bool,
    captures: Captures<'l>,
}

pub struct Tokenizer<'s, 'l> {
    registry: &'s dyn SyntaxLookup,
    hooks: RegexHooks,
    /// The syntax of the call when the registry holds it under its name:
    /// most targets are in it, and it needs no registry lookup.
    own: Option<&'s Syntax>,
    stack: FrameStack<'s, 'l>,
    max_depth: usize,
    line: &'l str,
    cursor: Cursor,
    line_continuation: bool,
    /// A byte index, as skylighting computes it, compared with the
    /// character column.
    first_nonspace: Option<usize>,
    captures: Captures<'l>,
    rule_depth: usize,
    /// The contexts whose rules an `IncludeRules` is trying now, to stop a
    /// cycle of includes.
    including: Vec<&'s Context>,
    /// The contexts of the targets of includes and pushes, by the address
    /// of the target name in the rule or context. Most highlight calls use
    /// few targets: the first [`LISTED_TARGETS`] are in a list, which is
    /// faster than a hash table; the others are in `more_targets`.
    targets: Vec<(*const ContextName, &'s Context)>,
    more_targets: AddressMap<*const ContextName, &'s Context>,
    /// The regular expression steps that the current line can still use.
    regex_budget: usize,
    /// The budget per byte of a line ([`REGEX_STEPS_PER_BYTE`]).
    pub regex_steps_per_byte: usize,
    /// The memory of the regular expression probe for the current line.
    dead_ends: regex::DeadEnds,
    /// All regular expression steps of the run, for the measurements.
    #[cfg(any(test, feature = "test-hooks"))]
    pub regex_steps: usize,
    #[cfg(any(test, feature = "test-hooks"))]
    pub regex_profile: HashMap<&'s str, (usize, usize)>,
    /// Runs the set search alone too for each call of a static pattern, and
    /// counts the calls where the two results differ.
    #[cfg(any(test, feature = "test-hooks"))]
    pub compare_engines: Option<(usize, usize)>,
    attempts: usize,
    /// For `RangeDetect`: for each end character, the position of a search
    /// and its result in the current line.
    range_memo: AddressMap<char, (usize, Option<usize>)>,
    /// Cached capture-independent stop masks across frames and code blocks.
    stop_masks: Vec<(*const Context, Option<(u128, usize)>)>,
    /// For keyword rules: the byte position in the current line, the
    /// delimiters (ASCII only) and the byte length of the word there.
    word_end: Option<(usize, u128, usize)>,
    /// Work counter for the linear-time test.
    #[cfg(any(test, feature = "test-hooks"))]
    pub steps: usize,
}

impl<'s, 'l> Tokenizer<'s, 'l> {
    pub fn new(
        registry: &'s dyn SyntaxLookup,
        hooks: RegexHooks,
        syntax: &'s Syntax,
        text: &'l str,
        max_depth: usize,
    ) -> Result<Self, String> {
        let start = lookup_context(syntax, &syntax.starting_context)
            .ok_or_else(|| "No starting context specified".to_string())?;
        let own = registry
            .get(&syntax.name)
            .filter(|own| std::ptr::eq(*own, syntax));
        Ok(Self::new_resolved(
            registry, hooks, start, own, text, max_depth,
        ))
    }

    fn new_resolved(
        registry: &'s dyn SyntaxLookup,
        hooks: RegexHooks,
        start: &'s Context,
        own: Option<&'s Syntax>,
        text: &'l str,
        max_depth: usize,
    ) -> Self {
        Tokenizer {
            registry,
            hooks,
            own,
            stack: FrameStack::with_root(Frame::new(start)),
            max_depth: max_depth.max(1),
            line: "",
            cursor: Cursor::new(text.is_empty()),
            line_continuation: false,
            first_nonspace: None,
            captures: Captures::default(),
            rule_depth: 0,
            including: Vec::new(),
            targets: Vec::new(),
            more_targets: AddressMap::default(),
            regex_budget: 0,
            regex_steps_per_byte: REGEX_STEPS_PER_BYTE,
            dead_ends: regex::DeadEnds::default(),
            #[cfg(any(test, feature = "test-hooks"))]
            regex_steps: 0,
            #[cfg(any(test, feature = "test-hooks"))]
            regex_profile: HashMap::new(),
            #[cfg(any(test, feature = "test-hooks"))]
            compare_engines: None,
            attempts: 0,
            range_memo: AddressMap::default(),
            stop_masks: Vec::new(),
            word_end: None,
            #[cfg(any(test, feature = "test-hooks"))]
            steps: 0,
        }
    }

    fn charge(&mut self, n: usize) {
        #[cfg(any(test, feature = "test-hooks"))]
        {
            self.steps += n;
        }
        let _ = n;
    }

    pub fn run(&mut self, text: &'l str) -> Result<Vec<SourceLine>, String> {
        self.run_until(text, None)
            .map_err(|error| error.to_string())
    }

    fn run_until(
        &mut self,
        text: &'l str,
        deadline: Option<Instant>,
    ) -> Result<Vec<SourceLine>, HighlightError> {
        let mut pieces = Vec::new();
        lines(text)
            .enumerate()
            .map(|(i, line)| {
                if i % DEADLINE_LINES == 0 && deadline.is_some_and(|d| Instant::now() >= d) {
                    return Err(HighlightError::DeadlinePassed);
                }
                pieces.clear();
                self.scan_line(line, i + 1, |piece| pieces.push(piece))
                    .map_err(HighlightError::Failed)?;
                Ok(normalize_inner(line, &pieces))
            })
            .collect()
    }

    #[inline(always)]
    fn top(&self) -> Option<&Frame<'s, 'l>> {
        self.stack.last()
    }

    #[inline(always)]
    fn top_context(&self) -> Result<&'s Context, String> {
        self.top()
            .map(|f| f.context)
            .ok_or_else(|| "Empty context stack".to_string())
    }

    #[inline(always)]
    fn rest(&self) -> &'l str {
        self.line.get(self.cursor.byte_pos..).unwrap_or("")
    }

    /// The character at the cursor.
    #[inline(always)]
    fn next_char(&self) -> Option<char> {
        match self.line.as_bytes().get(self.cursor.byte_pos) {
            Some(&b) if b < 128 => Some(char::from(b)),
            Some(_) => self.rest().chars().next(),
            None => None,
        }
    }

    fn snapshot(&self) -> Snapshot<'l> {
        Snapshot {
            cursor: self.cursor,
            line_continuation: self.line_continuation,
            captures: self.captures.clone(),
        }
    }

    fn restore(&mut self, s: Snapshot<'l>) {
        self.cursor = s.cursor;
        self.line_continuation = s.line_continuation;
        self.captures = s.captures;
    }

    pub fn scan_line(
        &mut self,
        line: &'l str,
        linenum: usize,
        mut emit: impl FnMut(Piece),
    ) -> Result<(), String> {
        self.line = line;
        self.cursor = Cursor::new(line.is_empty());
        self.line_continuation = false;
        self.first_nonspace = line.bytes().position(|b| !is_space_byte(b));
        if !self.range_memo.is_empty() {
            self.range_memo.clear();
        }
        self.word_end = None;
        self.dead_ends.clear();
        self.regex_budget = self.regex_steps_per_byte.saturating_mul(line.len() + 1);
        if line.is_empty() {
            self.switch_until_stable(|c| &c.line_empty_context)?;
            return Ok(());
        }
        while let Some(piece) = self.get_token()? {
            if let Some(piece) = piece {
                emit(piece);
            }
        }
        if self.cursor.endline {
            if !self.line_continuation {
                self.switch_until_stable(|c| &c.line_end_context)?;
            }
            Ok(())
        } else {
            Err(format!(
                "Could not match anything at line {linenum} column {}",
                self.cursor.char_column
            ))
        }
    }

    /// `handleEmptyLine` and `checkLineEnd`: applies the switches of each
    /// new top context until the stack stays the same or a context has no
    /// switches, at most `LOOP_LIMIT` times.
    fn switch_until_stable(
        &mut self,
        pick: fn(&Context) -> &Vec<ContextSwitch>,
    ) -> Result<(), String> {
        for _ in 0..LOOP_LIMIT {
            let switches = pick(self.top_context()?);
            if switches.is_empty() {
                return Ok(());
            }
            // Only the frames that the pops can reach can change.
            let len = self.stack.len();
            let pops = switches
                .iter()
                .filter(|s| matches!(s, ContextSwitch::Pop))
                .count()
                .min(len);
            let start = len - pops;
            let saved: Vec<&'s Context> = (start..len)
                .filter_map(|idx| self.stack.context_at(idx))
                .collect();
            self.switch(switches)?;
            let same = self.stack.len() == len
                && (start..len).zip(&saved).all(|(idx, c)| {
                    self.stack
                        .context_at(idx)
                        .is_some_and(|fc| std::ptr::eq(fc, *c))
                });
            if same {
                return Ok(());
            }
        }
        Ok(())
    }

    fn switch(&mut self, switches: &'s [ContextSwitch]) -> Result<(), String> {
        for s in switches {
            match s {
                ContextSwitch::Pop => {
                    if self.stack.len() > 1 {
                        self.stack.pop();
                    }
                }
                ContextSwitch::Push(target) => {
                    let (syn, name) = target;
                    let context = self
                        .target(target)
                        .ok_or_else(|| format!("Unknown syntax or context: ({syn:?},{name:?})"))?;
                    if self.stack.len() >= self.max_depth {
                        return Err(format!(
                            "Context stack deeper than {} at context {name}##{syn}",
                            self.max_depth
                        ));
                    }
                    self.stack.push(Frame::new(context));
                }
            }
        }
        Ok(())
    }

    /// The context of a target name. The cache key is the address of the
    /// name, which lives as long as the registry.
    fn target(&mut self, target: &'s ContextName) -> Option<&'s Context> {
        let key = std::ptr::from_ref(target);
        if let Some(&(k, context)) = self.targets.first()
            && k == key
        {
            return Some(context);
        }
        if let Some(&(_, context)) = self.targets.iter().find(|(k, _)| *k == key) {
            return Some(context);
        }
        if let Some(&context) = self.more_targets.get(&key) {
            return Some(context);
        }
        let (syn, name) = target;
        let syntax = match self.own {
            Some(own) if own.name == *syn => Some(own),
            _ => self.registry.get(syn),
        };
        let context = syntax.and_then(|s| lookup_context(s, name))?;
        if self.targets.len() < LISTED_TARGETS {
            self.targets.push((key, context));
        } else {
            self.more_targets.insert(key, context);
        }
        Some(context)
    }

    fn add_captures(&mut self) {
        if !self.captures.is_empty() {
            let captures = self.captures.clone();
            if let Some(top) = self.stack.last_mut() {
                top.captures = captures;
                if let Some(dynamic) = top.dynamic.as_mut() {
                    dynamic.clear();
                }
                top.stop_mask = None;
            }
        }
    }

    fn get_capture(&self, n: usize) -> Option<&str> {
        self.top().and_then(|f| f.captures.get(n))
    }
}
