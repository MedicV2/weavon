use super::*;
use weavon_ast::slicing::CellExt as _;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;

/// Tells whether `s` ends with two or more spaces/tabs, which can form a
/// trailing hard line break when a plain paragraph ends without a blank line.
#[inline]
pub fn ends_with_space_break(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2
        && matches!(bytes[bytes.len() - 1], b' ' | b'\t')
        && matches!(bytes[bytes.len() - 2], b' ' | b'\t')
}

/// Returns the contiguous slice `(src, start, end)` if all `lines` come from
/// the same shared buffer separated by single `'\n'` bytes with no modification.
#[inline]
pub(super) fn contiguous_lines_span(lines: &[Ln]) -> Option<(&Rc<str>, usize, usize)> {
    let first = lines.first()?;
    let start = first.off.get();
    let mut prev_end = first.end;
    let src_bytes = first.src.as_bytes();
    for line in &lines[1..] {
        if !Rc::ptr_eq(&line.src, &first.src)
            || line.off.get() != prev_end + 1
            || src_bytes.get(prev_end) != Some(&b'\n')
        {
            return None;
        }
        prev_end = line.end;
    }
    Some((&first.src, start, prev_end))
}

/// Lookup table for eager-blocker bytes (`[@\$<^{`).
const EAGER_BLOCKER: [bool; 256] = {
    let mut t = [false; 256];
    let bytes = b"[@\\$<^{";
    let mut i = 0;
    while i < bytes.len() {
        t[bytes[i] as usize] = true;
        i += 1;
    }
    t
};

#[inline]
pub(super) fn has_eager_blocker(bytes: &[u8]) -> bool {
    bytes.iter().any(|&b| EAGER_BLOCKER[usize::from(b)])
}

struct ParagraphScan {
    pub(super) line_count: usize,
    boundary: ParagraphBoundary,
    first_tag: Option<usize>,
    para_flags: u8,
    any_line_tagged: bool,
    ever_inside: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ParagraphBoundary {
    Continue,
    Plain,
    Paragraph,
}

impl Parser {
    /// Tells whether a bracket opened on some line in `at..at + m` closes at
    /// or after `at + m` before the paragraph ends, skipping literal inline
    /// tokens via `TokenIndex`. Results are cached per non-blank region on the
    /// shared `Tokens` handle (so nested unclosed containers never rescan), and
    /// both `is_tainted` and `cursor` advance monotonically in amortized O(1)
    /// time without binary searches.
    fn bracket_spans_at(
        &mut self,
        all: &[Ln],
        at: usize,
        m: usize,
        rules: TokenRules,
        fences: &mut FenceMemo,
        cursor: &mut Option<(usize, usize)>,
    ) -> bool {
        let offset = fences.tokens.offset;
        let view_at = offset + at;
        let view_end = offset + all.len();
        let target = view_at + m;

        let check_region = |region: &BracketRegion, cursor: &mut Option<(usize, usize)>| -> bool {
            if region.max_close.is_empty() {
                return false;
            }
            let (next_line, max_close) = cursor.get_or_insert((view_at, 0));
            while *next_line < target {
                if let Some(&c) = region.max_close.get(*next_line - region.start) {
                    *max_close = (*max_close).max(c);
                }
                *next_line += 1;
                crate::step(1);
            }
            *max_close >= target
        };

        // First try the local closed-container fallback if already populated.
        if let Some(local) = fences.local_brackets.as_mut()
            && local.covers(view_at, view_end) == Some(true)
        {
            return check_region(local, cursor);
        }

        // Next try the shared `Tokens` bracket cache (keeps up to 16 active
        // regions so alternating multi-line token parities never ping-pong).
        let shared = Rc::clone(fences.tokens.ensure_brackets());
        let mut preserve_outer = false;
        {
            let mut regions = shared.write_ref();
            for region in regions.iter_mut() {
                match region.covers(view_at, view_end) {
                    Some(true) => return check_region(region, cursor),
                    Some(false) => {}
                    None => {
                        if region.end > view_end && view_at >= region.start && view_at < region.end
                        {
                            preserve_outer = true;
                        }
                    }
                }
            }
        }

        let region = fences.tokens.bracket_region(all, at, rules);
        *cursor = None;
        let result = check_region(&region, cursor);
        if preserve_outer {
            fences.local_brackets = Some(region);
        } else {
            let mut regions = shared.write_ref();
            regions.retain(|r| r.end > view_at);
            if regions.len() >= 16 {
                regions.remove_at(0);
            }
            regions.push(region);
        }
        result
    }

    /// Parses a paragraph at line `at` of `all`, the slice of `fences`.
    pub fn paragraph(
        &mut self,
        all: &[Ln],
        at: usize,
        fences: &mut FenceMemo,
        out: &mut Vec<Block>,
    ) -> Result<usize> {
        let lines = all.get(at..).unwrap_or(&[]);
        let ParagraphScan {
            line_count: j,
            boundary,
            first_tag,
            para_flags,
            any_line_tagged,
            ever_inside,
        } = self.paragraph_extent(all, at, fences);
        let para_lines = lines.get(..j).unwrap_or(&[]);
        let is_last_no_nl = self.no_final_newline && at + j == all.len();
        let trailing_space_break = (self.in_list
            && boundary == ParagraphBoundary::Continue
            && at + j == all.len()
            && !is_last_no_nl)
            || (boundary == ParagraphBoundary::Plain
                && lines.get(j).is_some_and(|l| self.html_interrupts(l.t())));
        // The inline parse of the text, now or after all blocks, maps the
        // spans of its inlines with this map.
        if self.has_spans {
            (self.cold.span_expect_para)(self, para_lines);
        }
        let may_have_tag = (para_flags & (LN_HAS_LT | LN_HAS_BSLASH)) != 0;
        let may_block_eager = (para_flags & LN_HAS_EAGER_BLOCKER) != 0;
        // Skip redundant whole-paragraph `inline_block_tag` call when single-line
        // already checked `first_tag`, or multi-line has no `\`, was never inside
        // a multiline token, had no line tag, no continuation line starting with `<`,
        // and no line with an unclosed `<`.
        let skip_whole_tag = !may_have_tag
            || (para_lines.len() == 1 && first_tag.is_none())
            || (!any_line_tagged
                && !ever_inside
                && (para_flags & LN_HAS_BSLASH) == 0
                && !para_lines[1..]
                    .iter()
                    .any(|l| l.t().as_bytes().get(l.indent()) == Some(&b'<'))
                && para_lines.iter().all(|l| {
                    if !l.has_lt() {
                        return true;
                    }
                    let b = l.t().as_bytes();
                    match b.iter().rposition(|&c| c == b'<') {
                        Some(lt) => b.at(lt + 1..).contains(&b'>'),
                        None => true,
                    }
                }));
        let inlines = if let Some((src, raw_start, raw_end)) = contiguous_lines_span(para_lines) {
            let text = src.get(raw_start..raw_end).unwrap_or("");
            let tag_pos = if skip_whole_tag {
                None
            } else if para_lines.len() == 1 {
                first_tag
            } else {
                (self.cold.inline_block_tag)(self, text)
            };
            if let Some(k) = tag_pos
                && let Some(n) = (self.cold.paragraph_before_tag)(self, lines, text, k, out)?
            {
                return Ok(n);
            }
            let prev_no_nl = std::mem::replace(&mut self.no_trailing_newline, is_last_no_nl);
            let prev_sp_brk =
                std::mem::replace(&mut self.trailing_space_break, trailing_space_break);
            let trimmed = Self::trim_start_space(text);
            let trim_delta = text.len() - trimmed.len();
            let res = self.resolve_or_defer_text(
                trimmed,
                Some((src, raw_start + trim_delta, raw_end)),
                may_block_eager,
            );
            self.trailing_space_break = prev_sp_brk;
            self.no_trailing_newline = prev_no_nl;
            res
        } else {
            // Join into a reusable scratch buffer first so eager multi-line
            // paragraphs (e.g. blockquotes) do not allocate a temporary String.
            let mut scratch = std::mem::take(&mut self.scratch);
            scratch.clear();
            for (idx, line) in para_lines.iter().enumerate() {
                if idx > 0 {
                    scratch.push('\n');
                }
                scratch.push_str(line.t());
            }
            if !skip_whole_tag && let Some(k) = (self.cold.inline_block_tag)(self, &scratch) {
                let owned = scratch.clone();
                self.scratch = scratch;
                if let Some(n) = (self.cold.paragraph_before_tag)(self, lines, &owned, k, out)? {
                    return Ok(n);
                }
                let prev_no_nl = std::mem::replace(&mut self.no_trailing_newline, is_last_no_nl);
                let prev_sp_brk =
                    std::mem::replace(&mut self.trailing_space_break, trailing_space_break);
                let res = self.inline_or_placeholder(Self::trim_start_space(&owned));
                self.trailing_space_break = prev_sp_brk;
                self.no_trailing_newline = prev_no_nl;
                res
            } else {
                let prev_no_nl = std::mem::replace(&mut self.no_trailing_newline, is_last_no_nl);
                let prev_sp_brk =
                    std::mem::replace(&mut self.trailing_space_break, trailing_space_break);
                let trimmed = Self::trim_start_space(&scratch);
                let inlines = self.resolve_or_defer_text(trimmed, None, may_block_eager);
                self.trailing_space_break = prev_sp_brk;
                self.no_trailing_newline = prev_no_nl;
                self.scratch = scratch;
                inlines
            }
        };
        if boundary == ParagraphBoundary::Paragraph
            || (boundary == ParagraphBoundary::Continue && self.end_blank)
        {
            out.push(Block::Para(inlines));
        } else {
            out.push(Block::Plain(inlines));
        }
        // The block tag that ended the paragraph starts an HTML block, also
        // when it is indented by 4 spaces or more.
        if let Some(rest) = lines.get(j..)
            && rest.first().is_some_and(|l| self.html_interrupts(l.t()))
            && let Some(n) = (self.cold.html_block_at)(self, rest, out)?
        {
            return Ok(j + n);
        }
        Ok(j)
    }

    #[inline(always)]
    fn paragraph_extent(&mut self, all: &[Ln], at: usize, fences: &mut FenceMemo) -> ParagraphScan {
        let lines = all.get(at..).unwrap_or(&[]);
        let mut j = 1;
        let mut boundary = ParagraphBoundary::Continue;
        // The paragraph text ends at the first line with a block tag after
        // text, so that the text after the tag is not read again.
        let find_tag = |p: &Self, line: &Ln| -> Option<usize> {
            if line.has_lt() || line.has_bslash() {
                (p.cold.inline_block_tag)(p, line.t())
            } else {
                None
            }
        };
        let first_tag = lines.first().and_then(|l| find_tag(self, l));
        let mut tagged = first_tag.is_some();
        // The first line of the text that has no open comment yet.
        let mut scan_from = 0;
        let rules = self.token_rules(false);
        let mut covered = if lines.first().is_some_and(Ln::has_token_start) {
            fences.tokens.reach(all, at, rules) - at
        } else {
            0
        };
        // Tracks whether any line so far contains `[`, and a monotonic cursor
        // over the cached matched bracket pairs of this paragraph region.
        let mut saw_bracket = lines.first().is_some_and(Ln::has_lbracket);
        let mut para_flags = lines.first().map_or(0, Ln::flags);
        let mut bracket_cursor: Option<(usize, usize)> = None;
        let mut any_line_tagged = tagged;
        let mut ever_inside = false;
        // A tag in a bracket that closes on a later line does not end the
        // text: the tag search of the whole text skips the bracket.
        tagged = tagged
            && !(saw_bracket
                && self.bracket_spans_at(all, at, 1, rules, fences, &mut bracket_cursor));
        while let Some(line) = lines.get(j).filter(|_| !tagged) {
            crate::step(1);
            let inside = j <= covered;
            ever_inside |= inside;
            if line.is_blank() && !inside {
                // A comment or a processing instruction that is open at the
                // blank line continues the paragraph to the line of its end.
                if (para_flags & LN_HAS_LT) != 0
                    && let Some(m) = (self.cold.open_raw_end)(self, lines, scan_from..j, at, fences)
                {
                    scan_from = m;
                    para_flags |= LN_HAS_LT | LN_HAS_BSLASH | LN_HAS_EAGER_BLOCKER;
                    tagged = lines.get(m).is_some_and(|l| find_tag(self, l).is_some());
                    any_line_tagged |= tagged;
                    j = m + 1;
                    continue;
                }
                // So does a TeX environment that is open there.
                if (para_flags & LN_HAS_BSLASH) != 0
                    && let Some(m) = (self.cold.open_tex_end)(self, lines, scan_from..j)
                {
                    scan_from = m;
                    para_flags |= LN_HAS_LT | LN_HAS_BSLASH | LN_HAS_EAGER_BLOCKER;
                    j = m + 1;
                    continue;
                }
                boundary = ParagraphBoundary::Paragraph;
                break;
            }
            // Only a backtick fence with no space before it ends a paragraph.
            // A tilde fence or an indented fence is text of the paragraph,
            // and so is a fence line that closes a code span of the text.
            if !inside
                && line.t().starts_with('`')
                && self
                    .fenced_code(
                        lines.get(j..).unwrap_or(&[]),
                        at + j,
                        fences,
                        &mut Vec::new(),
                    )
                    .is_some()
            {
                boundary = ParagraphBoundary::Paragraph;
                break;
            }
            if !inside
                && !(self.no_final_newline
                    && at + j + 1 == all.len()
                    && self.needs_line_end(line.t()))
            {
                boundary = self.interrupts(line.t());
                // The inline parse reads a bracket with a closer on a later
                // line as one span, so a block tag in it is text (oracle:
                // `a [`, `<section>`, `]` gives one paragraph).
                if boundary == ParagraphBoundary::Plain
                    && self.html_interrupts(line.t())
                    && saw_bracket
                    && self.bracket_spans_at(all, at, j, rules, fences, &mut bracket_cursor)
                {
                    boundary = ParagraphBoundary::Continue;
                }
                if boundary != ParagraphBoundary::Continue {
                    break;
                }
            }
            para_flags |= line.flags();
            saw_bracket |= line.has_lbracket();
            let line_has_tag = !inside && find_tag(self, line).is_some();
            any_line_tagged |= line_has_tag;
            tagged = line_has_tag
                && !(saw_bracket
                    && self.bracket_spans_at(all, at, j + 1, rules, fences, &mut bracket_cursor));
            if !inside && line.has_token_start() {
                covered = fences.tokens.reach(all, at + j, rules) - at;
            }
            j += 1;
        }
        ParagraphScan {
            line_count: j,
            boundary,
            first_tag,
            para_flags,
            any_line_tagged,
            ever_inside,
        }
    }
}
