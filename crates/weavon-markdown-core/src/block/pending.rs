use super::*;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

/// The format name of a placeholder inline that indexes `Parser::pending_inlines`.
pub const PLACEHOLDER: &str = "\u{0}markdown";

/// Encodes a pending inline index as a compact ASCII decimal `Text` (inline in
/// `CompactString`, zero heap allocation).
#[inline]
pub fn encode_placeholder_index(mut idx: usize) -> Text {
    let mut buf = [0u8; 20];
    let mut start = buf.len();
    loop {
        start -= 1;
        *buf.at_mut(start) = b'0' + (idx % 10) as u8;
        idx /= 10;
        if idx == 0 {
            break;
        }
    }
    text_from(std::str::from_utf8(&buf[start..]).unwrap_or("0"))
}

/// Decodes a phase-1 placeholder inline into its `Parser::pending_inlines` index.
#[inline]
pub fn placeholder_index(format: &Format, text: &Text) -> Option<usize> {
    if format.as_str() != PLACEHOLDER {
        return None;
    }
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut acc = 0usize;
    for &b in bytes {
        let digit = b.checked_sub(b'0')?;
        if digit > 9 {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(usize::from(digit))?;
    }
    Some(acc)
}

/// Raw source text of a deferred inline run, borrowing the shared document
/// buffer when contiguous lines allow zero-copy slicing.
#[derive(Clone)]
pub enum PendingText {
    Shared(Rc<str>, usize, usize),
    Owned(Text),
}

impl PendingText {
    #[inline]
    pub fn as_str(&self) -> &str {
        match self {
            PendingText::Shared(src, start, end) => src.get(*start..*end).unwrap_or(""),
            PendingText::Owned(s) => s.as_str(),
        }
    }
}

/// Typed phase-1 deferred inline work item stored in `Parser::pending_inlines`.
#[derive(Clone)]
pub struct PendingInline {
    pub text: PendingText,
    pub source_line: u32,
    pub directory: Option<Text>,
    pub skip_plain: bool,
    pub no_trailing_newline: bool,
    pub trailing_space_break: bool,
}

impl Parser {
    fn push_pending(&mut self, text: PendingText, skip_plain: bool) -> Inline {
        let directory = if self.ext(Extension::RebaseRelativePaths) {
            let dir = self.source_directory();
            (!dir.is_empty()).then(|| text_from(dir))
        } else {
            None
        };
        let idx = self.pending_inlines.len();
        self.pending_inlines.push(PendingInline {
            text,
            source_line: self.source_line,
            directory,
            skip_plain,
            no_trailing_newline: self.no_trailing_newline,
            trailing_space_break: self.trailing_space_break,
        });
        Inline::raw_inline(Format::new(PLACEHOLDER), encode_placeholder_index(idx))
    }

    /// Makes a placeholder inline for raw Markdown text.
    pub fn placeholder(&mut self, text: &str) -> Inline {
        self.push_pending(PendingText::Owned(text_from(text)), false)
    }

    /// Makes a placeholder inline from an already-owned `Text`, avoiding a copy.
    pub fn placeholder_owned(&mut self, text: Text) -> Inline {
        self.push_pending(PendingText::Owned(text), false)
    }

    /// Makes a zero-copy placeholder inline borrowing `src[start..end]`.
    pub fn placeholder_shared(
        &mut self,
        src: Rc<str>,
        start: usize,
        end: usize,
        skip_plain: bool,
    ) -> Inline {
        self.push_pending(PendingText::Shared(src, start, end), skip_plain)
    }

    /// Tells whether `text` has no constructs that depend on forward references,
    /// document-order note/citation numbering, macros, raw HTML, task boxes, or
    /// path rebasing, so its inlines can be parsed immediately in phase 1.
    pub fn can_parse_eagerly(&self, text: &str) -> bool {
        if self.depth + 8 >= self.max_depth || self.ext(Extension::RebaseRelativePaths) {
            return false;
        }
        !text
            .as_bytes()
            .iter()
            .any(|&b| matches!(b, b'[' | b'@' | b'\\' | b'$' | b'<' | b'^' | b'{'))
    }

    /// Fast byte-level trim of Markdown `SPACE` (`' '`, `'\t'`, `'\n'`, `'\r'`).
    #[inline]
    pub fn trim_start_space(s: &str) -> &str {
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
        }
        s.get(i..).unwrap_or("")
    }

    /// Fast byte-level trim of leading and trailing Markdown `SPACE`.
    #[inline]
    pub fn trim_space(s: &str) -> &str {
        let bytes = s.as_bytes();
        let mut start = 0;
        while start < bytes.len() && matches!(bytes[start], b' ' | b'\t' | b'\n' | b'\r') {
            start += 1;
        }
        let mut end = bytes.len();
        while end > start && matches!(bytes[end - 1], b' ' | b'\t' | b'\n' | b'\r') {
            end -= 1;
        }
        s.get(start..end).unwrap_or("")
    }

    /// Parses `text` eagerly when safe, otherwise returns a single-element
    /// placeholder list for phase 2.
    pub fn inline_or_placeholder(&mut self, text: &str) -> Vec<Inline> {
        self.resolve_or_defer_text(text, None, true)
    }

    /// Unified eager/deferred inline decision for both paragraphs and cells.
    /// When `shared` is `Some((src, start, end))` covering `text`, deferral
    /// borrows `src` directly with zero copy.
    pub(super) fn resolve_or_defer_text(
        &mut self,
        text: &str,
        shared: Option<(&Rc<str>, usize, usize)>,
        may_block_eager: bool,
    ) -> Vec<Inline> {
        if self.depth + 8 < self.max_depth && !self.ext(Extension::RebaseRelativePaths) {
            // When the line-scanner already flagged a potential eager blocker
            // (`[@\$<^{`) on a contiguous paragraph slice, check for it first
            // to skip a doomed `try_parse_plain_inlines` scan.
            if may_block_eager && let Some((src, start, end)) = shared {
                if has_eager_blocker(text.as_bytes()) {
                    return vec![self.placeholder_shared(Rc::clone(src), start, end, true)];
                }
                if let Some(fast) = self.try_parse_plain_inlines(text) {
                    return fast;
                }
                return self.parse_inlines_skip_plain(text);
            }
            if let Some(fast) = self.try_parse_plain_inlines(text) {
                return fast;
            }
            if !may_block_eager || !has_eager_blocker(text.as_bytes()) {
                return self.parse_inlines_skip_plain(text);
            }
            return vec![match shared {
                Some((src, start, end)) => {
                    self.placeholder_shared(Rc::clone(src), start, end, true)
                }
                None => self.placeholder_non_plain(text),
            }];
        }
        vec![match shared {
            Some((src, start, end)) => self.placeholder_shared(Rc::clone(src), start, end, false),
            None => self.placeholder(text),
        }]
    }

    /// Like [`Parser::placeholder`], marking the text as already known not to
    /// be plain ASCII so phase 2 skips `try_parse_plain_inlines`.
    pub fn placeholder_non_plain(&mut self, text: &str) -> Inline {
        self.push_pending(PendingText::Owned(text_from(text)), true)
    }

    pub fn rebase_inline_target(&self, target: Text) -> Text {
        rebase_target(target, &self.inline_directory)
    }
}
