use super::*;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText;

/// Error returned when a source buffer, arena, or token index would exceed the
/// configured byte limit or the `TextSpan` representable range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpanLimit;

/// Byte range of a token's source text in either the parser's input or its
/// side arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextSpan {
    pub(super) start: u32,
    pub(super) len: u32,
}

impl TextSpan {
    #[inline]
    pub fn try_source(start: usize, len: usize) -> Result<Self, SpanLimit> {
        let end = start.checked_add(len).ok_or(SpanLimit)?;
        if end > MAX_SPAN_BYTES {
            return Err(SpanLimit);
        }
        Ok(Self {
            start: start as u32,
            len: len as u32,
        })
    }

    #[inline]
    pub fn try_arena(start: usize, len: usize) -> Result<Self, SpanLimit> {
        let end = start.checked_add(len).ok_or(SpanLimit)?;
        if end > MAX_SPAN_BYTES {
            return Err(SpanLimit);
        }
        Ok(Self {
            start: (start as u32) | ARENA_BIT,
            len: len as u32,
        })
    }

    #[inline]
    pub fn is_source(self) -> bool {
        (self.start & ARENA_BIT) == 0
    }

    #[inline]
    pub fn byte_start(self) -> usize {
        (self.start & !ARENA_BIT) as usize
    }

    #[inline]
    pub fn raw_start(self) -> u32 {
        self.start
    }

    #[inline]
    pub fn len(self) -> usize {
        self.len as usize
    }

    #[inline]
    pub fn is_empty(self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn slice(self, byte_offset: usize, byte_len: usize) -> Self {
        debug_assert!(byte_offset + byte_len <= self.len as usize);
        Self {
            start: self.start + byte_offset as u32,
            len: byte_len as u32,
        }
    }

    #[inline]
    pub fn try_offset_arena(self, delta: u32) -> Result<Self, SpanLimit> {
        if self.is_source() {
            Ok(self)
        } else {
            let start = self
                .byte_start()
                .checked_add(delta as usize)
                .ok_or(SpanLimit)?;
            Self::try_arena(start, self.len())
        }
    }
}

/// Side storage for synthetic / macro-persisted token text and rare inline
/// listing payloads (`\lstinline`, `\mintinline`).
#[derive(Debug)]
pub struct TextPool {
    pub(super) arena: String,
    pub(super) inline_codes: Vec<(Option<Text>, TextSpan)>,
    included: Vec<IncludedText>,
    max_arena_bytes: usize,
}

/// The text of an included file in the arena, with the file name and the
/// line and column of its first byte.
#[derive(Debug, Clone)]
struct IncludedText {
    arena_start: usize,
    len: usize,
    name: Text,
    line: u32,
    column: u32,
}

/// The line and the column of the end of `text` after a start at `line`
/// and `column`. A column counts characters.
fn advance_position(text: &str, line: u32, column: u32) -> (u32, u32) {
    match text.rsplit_once('\n') {
        Some((before, after)) => {
            let lines = u32::try_from(before.matches('\n').count() + 1).unwrap_or(u32::MAX);
            let column = u32::try_from(after.chars().count() + 1).unwrap_or(u32::MAX);
            (line.saturating_add(lines), column)
        }
        None => {
            let width = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
            (line, column.saturating_add(width))
        }
    }
}

impl Default for TextPool {
    fn default() -> Self {
        Self::with_max_bytes(MAX_SPAN_BYTES)
    }
}

impl TextPool {
    pub fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            arena: String::new(),
            inline_codes: Vec::new(),
            included: Vec::new(),
            max_arena_bytes: max_bytes.min(MAX_SPAN_BYTES),
        }
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub fn arena_len(&self) -> usize {
        self.arena.len()
    }

    #[inline]
    pub fn check_additional(&self, added: usize) -> Result<(), SpanLimit> {
        let new_len = self.arena.len().checked_add(added).ok_or(SpanLimit)?;
        if new_len > self.max_arena_bytes || new_len > MAX_SPAN_BYTES {
            return Err(SpanLimit);
        }
        Ok(())
    }

    #[inline]
    pub fn resolve<'a>(&'a self, input: &'a str, span: TextSpan) -> &'a str {
        let start = (span.start & !ARENA_BIT) as usize;
        let end = start + span.len as usize;
        if (span.start & ARENA_BIT) == 0 {
            input.at(start..end)
        } else {
            self.arena.at(start..end)
        }
    }

    pub fn push_str(&mut self, text: &str) -> Result<TextSpan, SpanLimit> {
        self.check_additional(text.len())?;
        let start = self.arena.len();
        let span = TextSpan::try_arena(start, text.len())?;
        self.arena.push_str(text);
        Ok(span)
    }

    pub fn intern_span(&mut self, input: &str, span: TextSpan) -> Result<TextSpan, SpanLimit> {
        if span.is_source() {
            let start = span.start as usize;
            let text = input.at(start..start + span.len as usize);
            self.push_str(text)
        } else {
            Ok(span)
        }
    }

    pub fn intern_tok(&mut self, input: &str, tok: &mut Tok) -> Result<(), SpanLimit> {
        tok.span = self.intern_span(input, tok.span)?;
        if let Kind::InlineCode(idx) = tok.kind()
            && let Some(body) = self.inline_codes.get(idx as usize).map(|(_, body)| *body)
            && body.is_source()
        {
            let interned = self.intern_span(input, body)?;
            self.inline_codes[idx as usize].1 = interned;
        }
        Ok(())
    }

    pub fn push_inline_code(
        &mut self,
        language: Option<Text>,
        body: TextSpan,
    ) -> Result<u32, SpanLimit> {
        let idx = u32::try_from(self.inline_codes.len()).map_err(|_| SpanLimit)?;
        self.inline_codes.push((language, body));
        Ok(idx)
    }

    pub fn inline_code<'a>(&'a self, input: &'a str, idx: u32) -> (Option<&'a str>, &'a str) {
        let (language, span) = self.inline_codes.at(idx as usize);
        (language.as_deref(), self.resolve(input, *span))
    }

    /// Commits a subset of source-backed `tokens` (e.g. an included file after
    /// truncating at `\endinput` or slicing a subfile) into `self`, copying
    /// only the active byte range of `source` referenced by `tokens`. The
    /// pool keeps `name` for the positions of the tokens.
    pub fn commit_source_tokens(
        &mut self,
        name: &str,
        source: &str,
        temp_pool: &TextPool,
        tokens: &mut [Tok],
    ) -> Result<(), SpanLimit> {
        if tokens.is_empty() {
            return Ok(());
        }
        let mut min_start = usize::MAX;
        let mut max_end = 0usize;
        let mut inline_count = 0usize;
        for tok in tokens.iter() {
            debug_assert!(tok.span.is_source());
            let s = tok.span.byte_start();
            let e = s + tok.span.len();
            min_start = min_start.min(s);
            max_end = max_end.max(e);
            if let Kind::InlineCode(idx) = tok.kind() {
                inline_count += 1;
                let (_, body) = temp_pool.inline_codes.at(idx as usize);
                debug_assert!(body.is_source());
                let bs = body.byte_start();
                let be = bs + body.len();
                min_start = min_start.min(bs);
                max_end = max_end.max(be);
            }
        }
        let kept = source.at(min_start..max_end);
        self.check_additional(kept.len())?;
        let new_codes = self
            .inline_codes
            .len()
            .checked_add(inline_count)
            .ok_or(SpanLimit)?;
        if u32::try_from(new_codes).is_err() {
            return Err(SpanLimit);
        }
        let arena_base = self.arena.len();
        TextSpan::try_arena(arena_base, kept.len())?;
        self.arena.push_str(kept);
        let (line, column) = advance_position(source.at(..min_start), 1, 1);
        self.included.push(IncludedText {
            arena_start: arena_base,
            len: kept.len(),
            name: name.into_text(),
            line,
            column,
        });
        for tok in tokens.iter_mut() {
            let rel_start = tok.span.byte_start() - min_start;
            tok.span = TextSpan::try_arena(arena_base + rel_start, tok.span.len())?;
            if let Kind::InlineCode(idx) = tok.kind() {
                let (lang, body) = temp_pool.inline_codes.at(idx as usize);
                let rel_body = body.byte_start() - min_start;
                let body_span = TextSpan::try_arena(arena_base + rel_body, body.len())?;
                let new_idx = self.push_inline_code(lang.clone(), body_span)?;
                tok.set_kind(Kind::InlineCode(new_idx));
            }
        }
        Ok(())
    }

    fn included_text(&self, span: TextSpan) -> Option<&IncludedText> {
        if span.is_source() {
            return None;
        }
        let offset = span.byte_start();
        let index = self
            .included
            .partition_point(|text| text.arena_start <= offset)
            .checked_sub(1)?;
        let text = &self.included[index];
        (offset < text.arena_start + text.len).then_some(text)
    }

    /// True for an arena span from an included file.
    pub fn is_included(&self, span: TextSpan) -> bool {
        self.included_text(span).is_some()
    }

    /// The file name, line and column of an arena span from an included
    /// file, or `None` for each other span.
    pub fn included_position(&self, span: TextSpan) -> Option<(&str, u32, u32)> {
        let text = self.included_text(span)?;
        let offset = span.byte_start();
        let before = self.arena.get(text.arena_start..offset)?;
        let (line, column) = advance_position(before, text.line, text.column);
        Some((&text.name, line, column))
    }

    /// Merges `other` into `self` and returns `(arena_delta, inline_code_delta)`
    /// to remap tokens originating from `other`.
    pub fn merge_from(&mut self, other: TextPool) -> Result<(u32, u32), SpanLimit> {
        self.check_additional(other.arena.len())?;
        let total_codes = self
            .inline_codes
            .len()
            .checked_add(other.inline_codes.len())
            .ok_or(SpanLimit)?;
        if u32::try_from(total_codes).is_err() {
            return Err(SpanLimit);
        }
        if self.arena.is_empty() && self.inline_codes.is_empty() {
            let max_arena_bytes = self.max_arena_bytes;
            *self = other;
            self.max_arena_bytes = max_arena_bytes;
            return Ok((0, 0));
        }
        let arena_delta = u32::try_from(self.arena.len()).map_err(|_| SpanLimit)?;
        let code_delta = u32::try_from(self.inline_codes.len()).map_err(|_| SpanLimit)?;
        let mut remapped = Vec::with_capacity(other.inline_codes.len());
        for (lang, span) in other.inline_codes {
            remapped.push((lang, span.try_offset_arena(arena_delta)?));
        }
        let arena_base = self.arena.len();
        self.arena.push_str(&other.arena);
        self.inline_codes.extend(remapped);
        self.included
            .extend(other.included.into_iter().map(|text| IncludedText {
                arena_start: arena_base + text.arena_start,
                ..text
            }));
        Ok((arena_delta, code_delta))
    }

    pub fn remap_tok(tok: &mut Tok, arena_delta: u32, code_delta: u32) -> Result<(), SpanLimit> {
        if arena_delta != 0 {
            tok.span = tok.span.try_offset_arena(arena_delta)?;
        }
        if code_delta != 0
            && let Kind::InlineCode(idx) = tok.kind()
        {
            let new_idx = idx.checked_add(code_delta).ok_or(SpanLimit)?;
            tok.set_kind(Kind::InlineCode(new_idx));
        }
        Ok(())
    }
}
