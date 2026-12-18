use super::*;
use weavon_ast::slicing::CellExt as _;

/// Shared lookup tables with a dirty flag so untouched parses reset in O(1).
#[derive(Default)]
pub struct TablesCell(pub(super) RefCell<Tables>);

impl TablesCell {
    #[inline(always)]
    pub fn borrow(&self) -> std::cell::Ref<'_, Tables> {
        self.0.read_ref()
    }

    #[inline(always)]
    pub fn borrow_mut(&self) -> std::cell::RefMut<'_, Tables> {
        let mut t = self.0.write_ref();
        t.dirty = true;
        t
    }

    #[inline(always)]
    pub(super) fn reset(&self) {
        let mut t = self.0.write_ref();
        if t.dirty {
            t.reset();
        }
    }
}

/// The memo of one parse, and the lookup tables that it shares with the
/// sub-parses of windows of its buffer.
#[derive(Default)]
pub struct Index {
    pub tables: Rc<TablesCell>,
    /// The memo of failed attempts, with the largest depth of a failure.
    /// A failure holds at each depth that is not larger. If the depth limit
    /// did not stop a parse inside the attempt, a smaller depth gives the
    /// same parse. If it did, the input is deeper than the limit, and the
    /// result stays limited in this way so that the time stays linear.
    pub(super) memo: MemoMap,
}

/// Fixed-slot count for `Tables::finds_fast`.
const FAST_FIND_SLOTS: usize = 28;

#[inline]
pub(super) fn find_slot(kind: Find) -> Option<usize> {
    Some(match kind {
        Find::Char('@') => 0,
        Find::Char('^') => 1,
        Find::Char('}') => 2,
        Find::Char('>') => 3,
        Find::Char('<') => 4,
        Find::Char('"') => 5,
        Find::Char('\'') => 6,
        Find::Char(']') => 7,
        Find::Char('[') => 8,
        Find::Char('\n') => 9,
        Find::Unescaped('"') => 10,
        Find::Unescaped('\'') => 11,
        Find::Unescaped('~') => 12,
        Find::Unescaped('^') => 13,
        Find::Unescaped('[') => 14,
        Find::QuoteCloser => 15,
        Find::MathBoundary => 16,
        Find::MathBrace => 17,
        Find::ScriptSpace => 18,
        Find::DoubleDollar => 19,
        Find::BlankLine => 20,
        Find::DoubleTilde => 21,
        Find::DoubleEquals => 22,
        Find::Space => 23,
        Find::Ender('*', 1) => 24,
        Find::Ender('*', 2) => 25,
        Find::Ender('_', 1) => 26,
        Find::Ender('_', 2) => 27,
        _ => return None,
    })
}

/// Lazily built lookup tables over the whole buffer, so that a failed opener
/// does not scan the rest of the text again. A sub-parse window starts after
/// a `[` or a `>` and ends before the matching `]` or `<`, so a match that
/// the tables give inside the window is a match of the window text too; a
/// match past the end of the window is no match.
#[derive(Default)]
pub struct Tables {
    /// True once any field has been populated since the last reset.
    dirty: bool,
    /// For each `[`, the byte index of its `]`, or `u32::MAX`.
    pub(super) brackets: Vec<u32>,
    pub(super) brackets_ready: bool,
    /// Start byte offsets of maximal backtick runs of lengths 1..=4.
    pub(super) code_runs_small: [Vec<usize>; 4],
    /// Start byte offsets of maximal backtick runs of length > 4.
    pub(super) code_runs_large: FastHashMap<usize, Vec<usize>>,
    pub(super) code_runs_ready: bool,
    /// Bitmask of valid slots in `finds_fast` (cleared in O(1) on reset).
    pub(super) finds_valid: u32,
    /// Fixed-slot cache for all hot `Find` variants (zero hashing).
    pub(super) finds_fast: [(usize, Option<usize>); FAST_FIND_SLOTS],
    /// Fallback map for rare `Find` variants (e.g. `Ender(_, 3)`).
    pub(super) finds_extra: FastHashMap<Find, (usize, Option<usize>)>,
    /// The same for literal patterns.
    pub(super) patterns: FastHashMap<Text, (usize, Option<usize>)>,
    /// The same for the CriticMarkup closers, which skip escaped
    /// characters and code spans.
    pub critic_closers: FastHashMap<&'static str, (usize, Option<usize>)>,
    /// The next closing dollar after the end of each TeX comment or braced group.
    pub(super) math_comments: FastHashMap<usize, Option<MathEnd>>,
    /// The closing brace of each TeX group, if present.
    pub(super) math_braces: FastHashMap<usize, Option<usize>>,
    /// For each byte offset `p`, the next unescaped `$`, `%`, or `{` at or after `p`
    /// (`u32::MAX` when none), built lazily in O(N) on the first `{` or `%` for O(1) lookup.
    pub(super) next_math_boundary: Vec<u32>,
    pub(super) math_boundaries_ready: bool,
    /// The positions of each `\end{name}`, by name.
    pub env_ends: Option<FastHashMap<Text, Vec<EnvEnd>>>,
    /// The TeX environments of the text, for the environments whose content
    /// `checks_nesting` checks.
    pub environments: Option<Box<dyn std::any::Any>>,
    /// For each `(`, the byte index of its `)`, or `u32::MAX`.
    pub(super) parens: Vec<u32>,
    pub(super) parens_ready: bool,
    /// Reusable stack for bracket and parenthesis matching.
    pub(super) pair_stack: Vec<usize>,
    /// For each `<span>` tag, the byte start of its closing tag.
    pub(super) spans: Option<FastHashMap<usize, usize>>,
}

/// Maximum number of distinct backtick run-length buckets retained across
/// paragraph resets. Dropping larger tables keeps subsequent short paragraphs
/// O(1) after a high-cardinality backtick paragraph.
pub(super) const MAX_RETAINED_CODE_RUN_LENGTHS: usize = 64;

impl Tables {
    /// Empties the tables for a new buffer. All collections keep their capacity,
    /// except `code_runs_large` which is reset if it grew past the retained-key cap.
    pub(super) fn reset(&mut self) {
        self.dirty = false;
        self.brackets_ready = false;
        self.code_runs_ready = false;
        for runs in &mut self.code_runs_small {
            runs.clear();
        }
        if self.code_runs_large.len() > MAX_RETAINED_CODE_RUN_LENGTHS {
            self.code_runs_large = FastHashMap::default();
        } else if !self.code_runs_large.is_empty() {
            for runs in self.code_runs_large.values_mut() {
                crate::step(1);
                runs.clear();
            }
        }
        self.finds_valid = 0;
        if !self.finds_extra.is_empty() {
            self.finds_extra.clear();
        }
        if !self.patterns.is_empty() {
            self.patterns.clear();
        }
        if !self.critic_closers.is_empty() {
            self.critic_closers.clear();
        }
        if !self.math_comments.is_empty() {
            self.math_comments.clear();
        }
        if !self.math_braces.is_empty() {
            self.math_braces.clear();
        }
        self.math_boundaries_ready = false;
        self.env_ends = None;
        self.environments = None;
        self.parens_ready = false;
        self.spans = None;
    }
}

/// Builds the extension-specialized byte classification table for
/// `Parser::try_parse_plain_inlines`:
/// 0 = ordinary ASCII word byte,
/// 1 = `' '`,
/// 2 = `'\t'` or `'\n'`,
/// 3 = bail to full inline parser,
/// 4 = `'-'` (only when `Smart` is enabled),
/// 5 = `'.'` (only when `Smart` is enabled).
pub fn build_plain_table(exts: weavon_core::Extensions) -> [u8; 256] {
    let mut t = [3u8; 256];
    let mut b = 0x21usize;
    while b < 0x7f {
        t[b] = 0;
        b += 1;
    }
    t[b' ' as usize] = 1;
    t[b'\t' as usize] = 2;
    t[b'\n' as usize] = 2;
    for &c in b"*_`\\[]!^~<$&@\"'={" {
        t[usize::from(c)] = 3;
    }
    if exts.contains(Extension::Emoji) || exts.contains(Extension::AutolinkBareUris) {
        t[b':' as usize] = 3;
    }
    if exts.contains(Extension::XTags) {
        t[b'#' as usize] = 3;
    }
    if exts.contains(Extension::Smart) {
        t[b'-' as usize] = 4;
        t[b'.' as usize] = 5;
    }
    t
}

/// Builds the extension-specialized byte classification table for
/// `Inl::seq_into_tracked`:
/// 0 = unconditionally plain ASCII literal byte,
/// 1 = needs 1-2 byte lookahead (`!`, `.` if Smart, `-` if Smart/Citations, `=` if Mark),
/// 2 = delimiter / whitespace / non-ASCII (stop plain run).
pub fn build_seq_table(exts: weavon_core::Extensions) -> [u8; 256] {
    let mut t = [0u8; 256];
    let mut b = 0x80usize;
    while b < 256 {
        t[b] = 2;
        b += 1;
    }
    for &c in b" \t\n\\*_`[]^~<$&@\"'" {
        t[usize::from(c)] = 2;
    }
    t[b'!' as usize] = 1;
    if exts.contains(Extension::Smart) {
        t[b'.' as usize] = 1;
        t[b'-' as usize] = 1;
    } else if exts.contains(Extension::Citations) {
        t[b'-' as usize] = 1;
    }
    if exts.contains(Extension::Emoji) {
        t[b':' as usize] = 2;
    }
    if exts.contains(Extension::Mark) {
        t[b'=' as usize] = 1;
    }
    if exts.contains(Extension::XTags) {
        t[b'#' as usize] = 2;
    }
    if exts.contains(Extension::XCriticmarkup) {
        t[b'{' as usize] = 2;
    }
    t
}

/// Bytes that may start a non-`Str` inline construct in `inline()` / `inline_inner()`.
/// Non-ASCII bytes (`>= 0x80`) are also marked `true` so fast word scanning stays ASCII-only.
pub(super) const SEQ_FAST_STOP: [bool; 256] = {
    let mut t = [false; 256];
    let mut b = 0x80usize;
    while b < 256 {
        t[b] = true;
        b += 1;
    }
    let special = b" \t\n\\*_`[]!^~<$&@\"'-.=:{#";
    let mut i = 0;
    while i < special.len() {
        t[special[i] as usize] = true;
        i += 1;
    }
    t
};
