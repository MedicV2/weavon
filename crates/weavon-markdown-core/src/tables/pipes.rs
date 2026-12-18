use super::*;

/// Small inline buffer for pipe-table columns/cells so tables with `<= 16`
/// columns never heap-allocate temporary column vectors.
pub enum SmallBuf<T: Copy> {
    Inline { buf: [T; 16], len: usize },
    Heap(Vec<T>),
}

impl<T: Copy> SmallBuf<T> {
    pub fn new(zero: T) -> Self {
        SmallBuf::Inline {
            buf: [zero; 16],
            len: 0,
        }
    }

    pub(super) fn clear(&mut self) {
        match self {
            SmallBuf::Inline { len, .. } => *len = 0,
            SmallBuf::Heap(v) => v.clear(),
        }
    }

    pub(super) fn push(&mut self, value: T) {
        match self {
            SmallBuf::Inline { buf, len } => {
                if *len < buf.len() {
                    buf[*len] = value;
                    *len += 1;
                } else {
                    let mut v = Vec::with_capacity(32);
                    v.extend_from_slice(buf.at(..*len));
                    v.push(value);
                    *self = SmallBuf::Heap(v);
                }
            }
            SmallBuf::Heap(v) => v.push(value),
        }
    }

    fn remove_first(&mut self) {
        match self {
            SmallBuf::Inline { buf, len } if *len > 0 => {
                buf.copy_within(1..*len, 0);
                *len -= 1;
            }
            SmallBuf::Inline { .. } => {}
            SmallBuf::Heap(v) if !v.is_empty() => {
                v.remove(0);
            }
            SmallBuf::Heap(_) => {}
        }
    }

    pub(super) fn pop(&mut self) {
        match self {
            SmallBuf::Inline { len, .. } if *len > 0 => *len -= 1,
            SmallBuf::Inline { .. } => {}
            SmallBuf::Heap(v) => {
                v.pop();
            }
        }
    }

    pub fn as_slice(&self) -> &[T] {
        match self {
            SmallBuf::Inline { buf, len } => buf.at(..*len),
            SmallBuf::Heap(v) => v.as_slice(),
        }
    }
}

/// Single-pass fast splitter for short (`<= 256` bytes) pipe rows free of
/// escapes, code spans, `$` (when `tex_math_dollars` is enabled), and `<`
/// (when `raw_html` is enabled).
/// Returns `Some(true)` if pipes were found, `Some(false)` if no pipe was
/// present, or `None` if a special byte requires the full `split_pipes` path.
pub(super) fn split_pipes_plain(
    line: &str,
    raw_html: bool,
    tex_math_dollars: bool,
    out: &mut SmallBuf<(usize, usize)>,
) -> Option<bool> {
    let bytes = line.as_bytes();
    if bytes.len() > 256 {
        return None;
    }
    out.clear();
    let mut cell_start = 0usize;
    let mut pipes = 0usize;
    for (index, &b) in bytes.iter().enumerate() {
        match b {
            b'|' => {
                pipes += 1;
                out.push((cell_start, index));
                cell_start = index + 1;
            }
            b'\\' | b'`' => return None,
            b'<' if raw_html => return None,
            b'$' if tex_math_dollars => return None,
            _ => {}
        }
    }
    crate::step(bytes.len());
    if pipes == 0 {
        return Some(false);
    }
    out.push((cell_start, line.len()));
    if out
        .as_slice()
        .first()
        .is_some_and(|&(s, e)| is_blank(line.get(s..e).unwrap_or("")))
    {
        out.remove_first();
    }
    if out
        .as_slice()
        .last()
        .is_some_and(|&(s, e)| is_blank(line.get(s..e).unwrap_or("")))
    {
        out.pop();
    }
    Some(true)
}

/// Splits a pipe table row at the pipes that are not escaped and not inside a
/// code span, TeX math span, or raw HTML tag/comment/processing instruction,
/// writing cell byte ranges `(start, end)` into `out`. Returns `false` when
/// the line has no such pipe.
pub fn split_pipes<P: CellParser>(
    line: &str,
    extensions: Extensions,
    parser: &mut P,
    out: &mut SmallBuf<(usize, usize)>,
) -> bool {
    if !parser.can_read() {
        out.clear();
        return false;
    }
    let raw_html = extensions.contains(Extension::RawHtml);
    let tex_math_dollars = extensions.contains(Extension::TexMathDollars);
    let tex_math_single = extensions.contains(Extension::TexMathSingleBackslash);
    let tex_math_double = extensions.contains(Extension::TexMathDoubleBackslash);
    if let Some(found) = split_pipes_plain(line, raw_html, tex_math_dollars, out) {
        return found;
    }
    out.clear();
    let bytes = line.as_bytes();
    let mut cell_start = 0usize;
    let mut pipes = 0usize;
    let mut scan = PipeScan::default();
    let mut index = 0usize;
    let mut iter_steps = 0usize;
    while let Some(&b) = bytes.get(index) {
        crate::step(1);
        if (iter_steps & 255) == 0 && !parser.can_read() {
            return false;
        }
        iter_steps += 1;
        let next = match b {
            b'\\' => scan.skip_escape(line, index, tex_math_single, tex_math_double, parser),
            b'`' => skip_code_span(bytes, index, parser),
            b'$' if tex_math_dollars => scan.skip_dollar_math(line, index, parser),
            b'<' if raw_html => scan.skip_html(line, index, parser),
            b'|' => {
                pipes += 1;
                out.push((cell_start, index));
                cell_start = index + 1;
                Ok(index + 1)
            }
            _ => Ok(index + 1),
        };
        let Ok(next) = next else {
            return false;
        };
        index = next;
    }
    if pipes == 0 {
        return false;
    }
    out.push((cell_start, line.len()));
    if out
        .as_slice()
        .first()
        .is_some_and(|&(s, e)| is_blank(line.get(s..e).unwrap_or("")))
    {
        out.remove_first();
    }
    if out
        .as_slice()
        .last()
        .is_some_and(|&(s, e)| is_blank(line.get(s..e).unwrap_or("")))
    {
        out.pop();
    }
    true
}

#[inline(always)]
fn skip_code_span(bytes: &[u8], index: usize, parser: &mut dyn CellParser) -> Result<usize, ()> {
    let mut run = 1;
    while bytes.get(index + run) == Some(&b'`') {
        run += 1;
        if (run & 255) == 0 && !parser.can_read() {
            return Err(());
        }
    }
    Ok(match closing_backticks(bytes, index + run, run, parser)? {
        Some(close) => close + run,
        None => index + run,
    })
}

#[derive(Default)]
struct PipeScan {
    pub(super) no_more_gt: bool,
    pub(super) next_gt: usize,
    no_more_comment_end: bool,
    pub(super) no_more_dquote: bool,
    pub(super) no_more_squote: bool,
    no_more_double_dollar: bool,
    inline_dollar_cache: Option<InlineDollarCache>,
    no_more_bs_paren: bool,
    no_more_bs_bracket: bool,
}

impl PipeScan {
    #[inline(always)]
    fn skip_escape(
        &mut self,
        line: &str,
        index: usize,
        tex_math_single: bool,
        tex_math_double: bool,
        parser: &mut dyn CellParser,
    ) -> Result<usize, ()> {
        let bytes = line.as_bytes();
        if tex_math_double
            && bytes.get(index + 1) == Some(&b'\\')
            && let Some(&open @ (b'(' | b'[')) = bytes.get(index + 2)
        {
            if let Some(end) = self.backslash_math(bytes, index + 3, 2, open, parser)? {
                return Ok(end);
            }
        } else if tex_math_single
            && let Some(&open @ (b'(' | b'[')) = bytes.get(index + 1)
            && let Some(end) = self.backslash_math(bytes, index + 2, 1, open, parser)?
        {
            return Ok(end);
        }
        let mut index = index + 1;
        if let Some(ch) = line.get(index..).and_then(|s| s.chars().next()) {
            index += ch.len_utf8();
        }
        Ok(index)
    }

    #[inline(always)]
    fn backslash_math(
        &mut self,
        bytes: &[u8],
        from: usize,
        slashes: usize,
        open: u8,
        parser: &mut dyn CellParser,
    ) -> Result<Option<usize>, ()> {
        let close = if open == b'(' { b')' } else { b']' };
        let no_more = if open == b'(' {
            &mut self.no_more_bs_paren
        } else {
            &mut self.no_more_bs_bracket
        };
        if *no_more {
            return Ok(None);
        }
        let end = closing_backslash_math(bytes, from, slashes, close, parser)?;
        if end.is_none() {
            *no_more = true;
        }
        Ok(end)
    }

    #[inline(always)]
    fn skip_dollar_math(
        &mut self,
        line: &str,
        index: usize,
        parser: &mut dyn CellParser,
    ) -> Result<usize, ()> {
        let bytes = line.as_bytes();
        if bytes.get(index + 1) != Some(&b'$') {
            let end =
                closing_inline_dollar(line, index + 1, &mut self.inline_dollar_cache, parser)?;
            return Ok(end.unwrap_or(index + 1));
        }
        if !self.no_more_double_dollar {
            match closing_double_dollar(bytes, index + 2, parser)? {
                Some(end) => return Ok(end),
                None => {
                    if bytes.get(index + 2..index + 4) != Some(b"$$") {
                        self.no_more_double_dollar = true;
                    }
                }
            }
        }
        Ok(index + 1)
    }

    #[inline(always)]
    fn skip_html(
        &mut self,
        line: &str,
        index: usize,
        parser: &mut dyn CellParser,
    ) -> Result<usize, ()> {
        let bytes = line.as_bytes();
        if !self.no_more_gt
            && bytes.get(index + 1) == Some(&b'?')
            && bytes.get(index + 2).is_some_and(u8::is_ascii_alphabetic)
        {
            let Some(rest) = bytes.get(index + 3..) else {
                return Ok(index + 1);
            };
            return Ok(match find_gt_checked(rest, parser)? {
                Some(end) => {
                    crate::step(end + 1);
                    index + 4 + end
                }
                None => {
                    crate::step(rest.len());
                    self.no_more_gt = true;
                    index + 1
                }
            });
        }
        if !self.no_more_comment_end
            && bytes.get(index..index + 4) == Some(b"<!--")
            && bytes.get(index + 4) != Some(&b'>')
            && bytes.get(index + 4..index + 6) != Some(b"->")
        {
            return Ok(match find_comment_end_checked(bytes, index + 4, parser)? {
                Some(end) => end,
                None => {
                    self.no_more_comment_end = true;
                    index + 1
                }
            });
        }
        if self.no_more_gt {
            return Ok(index + 1);
        }
        let end = html_tag_end_checked(
            line,
            index,
            &mut self.no_more_gt,
            &mut self.next_gt,
            &mut self.no_more_dquote,
            &mut self.no_more_squote,
            parser,
        )?;
        Ok(end.unwrap_or(index + 1))
    }
}
