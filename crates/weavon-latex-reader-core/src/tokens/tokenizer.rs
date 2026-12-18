use super::*;
use weavon_ast::slicing::SliceExt as _;

const CLS_OTHER: u8 = 0;

const CLS_ALNUM: u8 = 1;

const CLS_SPACE: u8 = 2;

const CLS_BACKSLASH: u8 = 3;

const CLS_NEWLINE: u8 = 4;

const CLS_OPEN: u8 = 5;

const CLS_CLOSE: u8 = 6;

const CLS_DOLLAR: u8 = 7;

const CLS_TAB: u8 = 8;

const CLS_SUP: u8 = 9;

const CLS_SUB: u8 = 10;

const CLS_TILDE: u8 = 11;

const CLS_HASH: u8 = 12;

const CLS_PERCENT: u8 = 13;

const CLS_NON_ASCII: u8 = 14;

const BYTE_CLASS: [u8; 256] = {
    let mut t = [CLS_OTHER; 256];
    let mut b = b'a';
    while b <= b'z' {
        t[b as usize] = CLS_ALNUM;
        b += 1;
    }
    let mut b = b'A';
    while b <= b'Z' {
        t[b as usize] = CLS_ALNUM;
        b += 1;
    }
    let mut b = b'0';
    while b <= b'9' {
        t[b as usize] = CLS_ALNUM;
        b += 1;
    }
    t[b' ' as usize] = CLS_SPACE;
    t[b'\t' as usize] = CLS_SPACE;
    t[b'\\' as usize] = CLS_BACKSLASH;
    t[b'\n' as usize] = CLS_NEWLINE;
    t[b'{' as usize] = CLS_OPEN;
    t[b'}' as usize] = CLS_CLOSE;
    t[b'$' as usize] = CLS_DOLLAR;
    t[b'&' as usize] = CLS_TAB;
    t[b'^' as usize] = CLS_SUP;
    t[b'_' as usize] = CLS_SUB;
    t[b'~' as usize] = CLS_TILDE;
    t[b'#' as usize] = CLS_HASH;
    t[b'%' as usize] = CLS_PERCENT;
    let mut b = 0x80usize;
    while b < 256 {
        t[b] = CLS_NON_ASCII;
        b += 1;
    }
    t
};

const IS_ASCII_ALPHA: [bool; 256] = {
    let mut t = [false; 256];
    let mut b = b'a';
    while b <= b'z' {
        t[b as usize] = true;
        b += 1;
    }
    let mut b = b'A';
    while b <= b'Z' {
        t[b as usize] = true;
        b += 1;
    }
    t
};

/// Returns `true` if a control word beginning with `(b0, b1)` may require special
/// tokenizer handling (`begingroup`, `begin`, `chapter`, `endgroup`, `ExplSyntax*`,
/// `href`, `lstinline`, `makeat*`, `mintinline`, `nolinkurl`, `par`, `part`, `url`, `verb`).
#[inline(always)]
fn is_tokenizer_special_word(b0: u8, b1: u8) -> bool {
    matches!(
        (b0, b1),
        (b'b', b'e')
            | (b'c', b'h')
            | (b'e', b'n')
            | (b'E', b'x')
            | (b'h', b'r')
            | (b'l', b's')
            | (b'm', b'a' | b'i')
            | (b'n', b'o')
            | (b'p', b'a')
            | (b'u', b'r')
            | (b'v', b'e')
    )
}

pub(super) struct Tokenizer<'a, 'p> {
    pub(super) input: &'a str,
    pub(super) bytes: &'a [u8],
    pub(super) pos: usize,
    pub(super) at_letter: bool,
    pub(super) expl_syntax: bool,
    pub(super) literate_haskell: bool,
    pub(super) input_is_ascii: bool,
    pub(super) coalesce_text_runs: bool,
    pub(super) extra_logical_tokens: usize,
    pub(super) has_text_runs: bool,
    pub(super) out: Vec<Tok>,
    /// The end byte offset of the line that `line_last` describes.
    pub(super) line_end: usize,
    /// For the rest of the line before `line_end`: the last byte offset of
    /// each character, so that a `\verb` without its end delimiter is
    /// found in constant time.
    pub(super) line_last: HashMap<char, usize>,
    pub(super) pool: &'p mut TextPool,
    /// `0` for source spans, or `base | ARENA_BIT` for arena spans (branchless).
    pub(super) base_start: u32,
    pub(super) has_part: bool,
    pub(super) has_chapter: bool,
    /// When true, stops tokenizing at the first top-level `\endinput`.
    pub(super) stop_at_endinput: bool,
    /// Tracks `{` / `\begingroup` nesting for `stop_at_endinput`.
    pub(super) open_groups: usize,
    /// Deferred limit error recorded during tokenization.
    pub(super) error: Option<SpanLimit>,
}

impl<'a> Tokenizer<'a, '_> {
    #[inline]
    pub(super) fn make_span(&self, start: usize, end: usize) -> TextSpan {
        TextSpan {
            start: self.base_start + start as u32,
            len: (end - start) as u32,
        }
    }

    #[inline]
    pub(super) fn push_ascii(&mut self, kind: Kind, byte_len: usize) {
        let start = self.pos;
        let end = start + byte_len;
        self.pos = end;
        self.out.push(Tok::new(kind, self.make_span(start, end)));
    }

    /// Emits a token spanning `self.pos..end`.
    #[inline]
    pub(super) fn take_to(&mut self, kind: Kind, end: usize) {
        let start = self.pos;
        self.pos = end;
        self.out.push(Tok::new(kind, self.make_span(start, end)));
    }

    #[inline]
    pub(super) fn skip_spaces_from(&self, mut i: usize) -> usize {
        let bytes = self.bytes;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        i
    }

    pub(super) fn run(&mut self) -> Result<(), SpanLimit> {
        let bytes = self.bytes;
        let len = bytes.len();
        let track_groups = self.stop_at_endinput;
        let mut fast_bs = !self.at_letter && !self.expl_syntax && !track_groups;
        let mut out = std::mem::take(&mut self.out);
        let mut pos = self.pos;
        let mut prev_escaped_nl = false;
        while pos < len {
            let b = bytes[pos];
            match BYTE_CLASS[usize::from(b)] {
                CLS_ALNUM => {
                    prev_escaped_nl = false;
                    pos = self.alnum_run(&mut out, pos);
                }
                CLS_SPACE => pos = self.space_run(&mut out, pos),
                CLS_BACKSLASH => {
                    pos = self.backslash(&mut out, pos, &mut fast_bs, &mut prev_escaped_nl);
                }
                CLS_NEWLINE => pos = self.newline(&mut out, pos, &mut prev_escaped_nl),
                CLS_OPEN => {
                    prev_escaped_nl = false;
                    if track_groups {
                        self.open_groups += 1;
                    }
                    pos = self.one_byte(&mut out, KindTag::Open, 0, pos);
                }
                CLS_CLOSE => {
                    prev_escaped_nl = false;
                    if track_groups {
                        self.open_groups = self.open_groups.saturating_sub(1);
                    }
                    pos = self.one_byte(&mut out, KindTag::Close, 0, pos);
                }
                CLS_OTHER => {
                    prev_escaped_nl = false;
                    pos = self.one_byte(&mut out, KindTag::Other, u32::from(b), pos);
                }
                CLS_DOLLAR => {
                    prev_escaped_nl = false;
                    pos = self.one_byte(&mut out, KindTag::Dollar, 0, pos);
                }
                CLS_TAB => {
                    prev_escaped_nl = false;
                    pos = self.one_byte(&mut out, KindTag::Tab, 0, pos);
                }
                CLS_SUP => {
                    prev_escaped_nl = false;
                    pos = self.one_byte(&mut out, KindTag::Sup, 0, pos);
                }
                CLS_SUB => {
                    prev_escaped_nl = false;
                    pos = self.one_byte(&mut out, KindTag::Sub, 0, pos);
                }
                CLS_TILDE => {
                    prev_escaped_nl = false;
                    pos = self.one_byte(&mut out, KindTag::Tilde, 0, pos);
                }
                CLS_HASH => {
                    prev_escaped_nl = false;
                    pos = self.hash(&mut out, pos);
                }
                CLS_PERCENT => {
                    prev_escaped_nl = false;
                    pos = self.percent_comment(&mut out, pos);
                }
                _ => {
                    prev_escaped_nl = false;
                    let Some(next) = self.non_ascii(&mut out, pos) else {
                        break;
                    };
                    pos = next;
                }
            }
        }
        self.out = out;
        self.pos = pos;
        if let Some(err) = self.error {
            return Err(err);
        }
        Ok(())
    }

    #[inline(always)]
    fn one_byte(&self, out: &mut Vec<Tok>, tag: KindTag, payload: u32, pos: usize) -> usize {
        out.push(Tok::from_raw(
            tag,
            payload,
            TextSpan {
                start: self.base_start + pos as u32,
                len: 1,
            },
        ));
        pos + 1
    }

    #[inline(always)]
    fn alnum_run(&mut self, out: &mut Vec<Tok>, mut pos: usize) -> usize {
        let bytes = self.bytes;
        let len = bytes.len();
        let base_start = self.base_start;
        let is_ascii = self.input_is_ascii;
        let start = pos;
        pos += 1;
        while pos < len && BYTE_CLASS[usize::from(bytes[pos])] == CLS_ALNUM {
            pos += 1;
        }
        if !is_ascii && pos < len && bytes[pos] >= 0x80 {
            self.out = std::mem::take(out);
            self.pos = start;
            self.letters_unicode(pos);
            pos = self.pos;
            *out = std::mem::take(&mut self.out);
        } else if self.coalesce_text_runs
            && pos + 1 < len
            && bytes.copy_at(pos) == b' '
            && BYTE_CLASS[usize::from(bytes[pos + 1])] == CLS_ALNUM
        {
            let mut run_end = pos;
            let mut words = 1u32;
            let mut scan = pos;
            while scan + 1 < len
                && bytes.copy_at(scan) == b' '
                && BYTE_CLASS[usize::from(bytes[scan + 1])] == CLS_ALNUM
            {
                let mut w_end = scan + 2;
                while w_end < len && BYTE_CLASS[usize::from(bytes[w_end])] == CLS_ALNUM {
                    w_end += 1;
                }
                if !is_ascii && w_end < len && bytes[w_end] >= 0x80 {
                    break;
                }
                run_end = w_end;
                words += 1;
                scan = w_end;
            }
            if words >= 2 {
                out.push(Tok::from_raw(
                    KindTag::TextRun,
                    words,
                    TextSpan {
                        start: base_start + start as u32,
                        len: (run_end - start) as u32,
                    },
                ));
                self.extra_logical_tokens += (words as usize) * 2 - 2;
                self.has_text_runs = true;
                pos = run_end;
            } else {
                out.push(Tok::from_raw(
                    KindTag::Letters,
                    0,
                    TextSpan {
                        start: base_start + start as u32,
                        len: (pos - start) as u32,
                    },
                ));
            }
        } else {
            out.push(Tok::from_raw(
                KindTag::Letters,
                0,
                TextSpan {
                    start: base_start + start as u32,
                    len: (pos - start) as u32,
                },
            ));
            if pos < len && bytes[pos] == b' ' {
                pos = self.space_run(out, pos);
            }
        }
        pos
    }

    #[inline(always)]
    fn space_run(&self, out: &mut Vec<Tok>, mut pos: usize) -> usize {
        let bytes = self.bytes;
        let len = bytes.len();
        let start = pos;
        pos += 1;
        if pos < len && BYTE_CLASS[usize::from(bytes[pos])] == CLS_SPACE {
            pos += 1;
            while pos < len && BYTE_CLASS[usize::from(bytes[pos])] == CLS_SPACE {
                pos += 1;
            }
        }
        out.push(Tok::from_raw(
            KindTag::Space,
            0,
            TextSpan {
                start: self.base_start + start as u32,
                len: (pos - start) as u32,
            },
        ));
        pos
    }

    #[inline(always)]
    pub(super) fn backslash(
        &mut self,
        out: &mut Vec<Tok>,
        pos: usize,
        fast_bs: &mut bool,
        prev_escaped_nl: &mut bool,
    ) -> usize {
        let bytes = self.bytes;
        let len = bytes.len();
        let base_start = self.base_start;
        if *fast_bs {
            let start = pos;
            let mut end = start + 1;
            while end < len && IS_ASCII_ALPHA[usize::from(bytes[end])] {
                end += 1;
            }
            if end == len || bytes.copy_at(end) < 0x80 {
                let word_len = end - (start + 1);
                if word_len == 0 {
                    if end < len {
                        let next_b = bytes[end];
                        if next_b != b'\n' {
                            *prev_escaped_nl = false;
                            out.push(Tok::from_raw(
                                KindTag::Symbol,
                                u32::from(next_b),
                                TextSpan {
                                    start: base_start + start as u32,
                                    len: 2,
                                },
                            ));
                            return start + 2;
                        }
                    }
                } else if word_len < 3
                    || !is_tokenizer_special_word(
                        bytes.copy_at(start + 1),
                        bytes.copy_at(start + 2),
                    )
                {
                    *prev_escaped_nl = false;
                    out.push(Tok::from_raw(
                        KindTag::Word,
                        0,
                        TextSpan {
                            start: base_start + start as u32,
                            len: (end - start) as u32,
                        },
                    ));
                    return end;
                }
            }
        }
        self.out = std::mem::take(out);
        self.pos = pos;
        self.control_sequence();
        *out = std::mem::take(&mut self.out);
        *fast_bs = !self.at_letter && !self.expl_syntax && !self.stop_at_endinput;
        *prev_escaped_nl = out
            .last()
            .is_some_and(|t| t.tag == KindTag::Symbol && t.payload == u32::from(b'\n'));
        self.pos
    }

    #[inline(always)]
    pub(super) fn newline(
        &self,
        out: &mut Vec<Tok>,
        pos: usize,
        prev_escaped_nl: &mut bool,
    ) -> usize {
        let bytes = self.bytes;
        let len = bytes.len();
        let base_start = self.base_start;
        let start = pos;
        let mut end = start + 1;
        if !*prev_escaped_nl && end < len && !matches!(bytes[end], b' ' | b'\t' | b'\n') {
            out.push(Tok::from_raw(
                KindTag::Newline,
                0,
                TextSpan {
                    start: base_start + start as u32,
                    len: 1,
                },
            ));
            return end;
        }
        let mut breaks = 0u32;
        let mut after_spaces;
        loop {
            after_spaces = end;
            while after_spaces < len && matches!(bytes[after_spaces], b' ' | b'\t') {
                after_spaces += 1;
            }
            if after_spaces < len && bytes[after_spaces] == b'\n' {
                end = after_spaces + 1;
                breaks += 1;
            } else {
                break;
            }
        }
        let at_end = !self.stop_at_endinput && after_spaces >= len;
        let tag = if breaks == 0 && !at_end && !*prev_escaped_nl {
            KindTag::Newline
        } else {
            KindTag::Par
        };
        *prev_escaped_nl = false;
        out.push(Tok::from_raw(
            tag,
            0,
            TextSpan {
                start: base_start + start as u32,
                len: (end - start) as u32,
            },
        ));
        end
    }

    #[inline(always)]
    fn hash(&self, out: &mut Vec<Tok>, pos: usize) -> usize {
        let (param, n) = match self.bytes.get(pos + 1).copied() {
            Some(d @ b'0'..=b'9') => (u32::from(d - b'0'), 2u32),
            _ => (0u32, 1u32),
        };
        out.push(Tok::from_raw(
            KindTag::Param,
            param,
            TextSpan {
                start: self.base_start + pos as u32,
                len: n,
            },
        ));
        pos + n as usize
    }

    #[inline(always)]
    fn percent_comment(&self, out: &mut Vec<Tok>, pos: usize) -> usize {
        let bytes = self.bytes;
        let len = bytes.len();
        let start = pos;
        let mut end = pos + 1;
        while end < len && bytes[end] != b'\n' {
            end += 1;
        }
        out.push(Tok::from_raw(
            KindTag::Comment,
            0,
            TextSpan {
                start: self.base_start + start as u32,
                len: (end - start) as u32,
            },
        ));
        end
    }

    #[inline(always)]
    fn non_ascii(&mut self, out: &mut Vec<Tok>, pos: usize) -> Option<usize> {
        let ch = self.input.at(pos..).chars().next()?;
        if ch.is_alphanumeric() {
            self.out = std::mem::take(out);
            self.pos = pos;
            self.letters_unicode(pos + ch.len_utf8());
            *out = std::mem::take(&mut self.out);
            return Some(self.pos);
        }
        let start = pos;
        let n = ch.len_utf8();
        out.push(Tok::from_raw(
            KindTag::Other,
            ch as u32,
            TextSpan {
                start: self.base_start + start as u32,
                len: n as u32,
            },
        ));
        Some(pos + n)
    }

    /// Continues scanning a `Kind::Letters` run that contains non-ASCII chars.
    fn letters_unicode(&mut self, mut end: usize) {
        for ch in self.input.at(end..).chars() {
            if ch.is_alphanumeric() {
                end += ch.len_utf8();
            } else {
                break;
            }
        }
        self.take_to(Kind::Letters, end);
    }

    fn control_sequence(&mut self) {
        let bytes = self.bytes;
        let len = bytes.len();
        let start = self.pos;
        let mut end = start + 1;
        while end < len {
            let b = bytes[end];
            if b.is_ascii_alphabetic()
                || (self.at_letter && b == b'@')
                || (self.expl_syntax && matches!(b, b':' | b'_'))
            {
                end += 1;
            } else if b >= 0x80 {
                if let Some(ch) = self.input.at(end..).chars().next()
                    && ch.is_alphabetic()
                {
                    end += ch.len_utf8();
                } else {
                    break;
                }
            } else {
                break;
            }
        }
        if end == start + 1 {
            if start + 1 >= len {
                self.push_ascii(Kind::Other('\\'), 1);
                return;
            }
            let next_b = bytes[start + 1];
            if next_b == b'\n' {
                self.push_ascii(Kind::Symbol('\n'), 2);
                return;
            }
            if next_b < 0x80 {
                self.push_ascii(Kind::Symbol(next_b as char), 2);
            } else if let Some(ch) = self.input.at(start + 1..).chars().next() {
                let tok_end = start + 1 + ch.len_utf8();
                self.pos = tok_end;
                self.out
                    .push(Tok::new(Kind::Symbol(ch), self.make_span(start, tok_end)));
            }
            return;
        }
        let name = self.input.at(start + 1..end);
        if matches!(name, "begingroup" | "endgroup") {
            let after_spaces = self.skip_spaces_from(end);
            let open = name == "begingroup";
            self.open_groups = if open {
                self.open_groups + 1
            } else {
                self.open_groups.saturating_sub(1)
            };
            self.push_ascii(Kind::Word, after_spaces - start);
            if let Some(tok) = self.out.last_mut() {
                tok.set_group_word(open);
            }
            return;
        }
        if name == "par" {
            self.push_ascii(Kind::Par, end - start);
            return;
        }
        if self.stop_at_endinput && self.open_groups == 0 && name == "endinput" {
            self.pos = len;
            return;
        }
        self.take_to(Kind::Word, end);
        weavon_ast::match_name! { name,
            "part" => self.has_part = true,
            "chapter" => self.has_chapter = true,
            "makeatletter" => self.at_letter = true,
            "makeatother" => self.at_letter = false,
            "ExplSyntaxOn" => self.expl_syntax = true,
            "ExplSyntaxOff" => self.expl_syntax = false,
            "verb" => self.verb(),
            "lstinline" | "mintinline" => self.inline_listing(name),
            "begin" => self.verbatim_environment(),
            "url" | "href" | "nolinkurl" => self.verbatim_argument(),
            _ => {}
        }
    }

    pub(super) fn skip_spaces_and_single_newline_from(&self, mut pos: usize) -> usize {
        pos = self.skip_spaces_from(pos);
        if self.bytes.get(pos) == Some(&b'\n') {
            let after_nl = self.skip_spaces_from(pos + 1);
            if self.bytes.get(after_nl) != Some(&b'\n') {
                return after_nl;
            }
        }
        pos
    }
}
