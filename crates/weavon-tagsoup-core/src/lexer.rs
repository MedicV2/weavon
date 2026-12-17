use weavon_core::shared::{is_haskell_alphanum, named_entity};

use super::*;

mod attributes;

struct CompactLexer<'a> {
    input: &'a str,
    /// The byte offset of the current character.
    byte: usize,
    tokens: Vec<CompactToken>,
    attrs: Vec<CompactAttr>,
    arena: String,
    wide_spans: Vec<(usize, usize)>,
    text: TextBuf,
    text_start: usize,
    /// Conservative hint: `true` when every emitted tag and attribute name is
    /// already in Pandoc's canonical form (ASCII lowercase without namespace
    /// prefix, or uppercase `<!...>` declaration).
    all_canonical: bool,
}

/// Splits `input` into a `Copy`, zero-drop [`CompactTokens`] stream along with
/// a conservative `all_canonical` hint.
pub fn tokenize_compact(input: &str) -> (CompactTokens, bool) {
    // Conservative capacity estimates avoid a full pre-pass over `input` and
    // prevent adversarial over-reservation on inputs like `<=======...`.
    let token_cap = (input.len() / 12).clamp(16, 1 << 20);
    let attr_cap = (input.len() / 24).clamp(8, 1 << 19);
    let mut lexer = CompactLexer {
        input,
        byte: 0,
        tokens: Vec::with_capacity(token_cap),
        attrs: Vec::with_capacity(attr_cap),
        arena: String::new(),
        wide_spans: Vec::new(),
        text: TextBuf::Empty,
        text_start: 0,
        all_canonical: true,
    };
    lexer.data();
    (
        CompactTokens {
            tokens: lexer.tokens,
            attrs: lexer.attrs,
            arena: lexer.arena,
            wide_spans: lexer.wide_spans,
        },
        lexer.all_canonical,
    )
}

/// The `isAlpha` function of GHC, which accepts the Unicode categories L*.
pub fn is_haskell_alpha(c: char) -> bool {
    is_haskell_alphanum(c) && !c.is_numeric()
}

#[inline]
fn is_white(c: char) -> bool {
    c.is_ascii() && (BYTE_FLAGS[c as usize] & FLAG_WHITE) != 0
}

#[inline]
fn is_unquoted_end_byte(b: u8, xml: bool) -> bool {
    let mask = if xml {
        FLAG_UNQUOTED_END | FLAG_XML_Q
    } else {
        FLAG_UNQUOTED_END
    };
    (BYTE_FLAGS[usize::from(b)] & mask) != 0
}

impl<'a> CompactLexer<'a> {
    #[inline]
    fn eof(&self) -> bool {
        self.byte >= self.input.len()
    }

    #[inline]
    fn head_byte(&self) -> u8 {
        self.input.as_bytes().get(self.byte).copied().unwrap_or(0)
    }

    /// The current character, or NUL at the end of the input as upstream does.
    #[inline]
    fn head(&self) -> char {
        match self.input.as_bytes().get(self.byte) {
            Some(&b) if b < 0x80 => char::from(b),
            Some(_) => self
                .input
                .get(self.byte..)
                .and_then(|rest| rest.chars().next())
                .unwrap_or('\0'),
            None => '\0',
        }
    }

    #[inline]
    fn advance(&mut self) {
        if let Some(&b) = self.input.as_bytes().get(self.byte) {
            if b < 0x80 {
                self.byte += 1;
            } else {
                let c = self
                    .input
                    .get(self.byte..)
                    .and_then(|rest| rest.chars().next())
                    .unwrap_or('\0');
                self.byte += c.len_utf8();
            }
        }
    }

    /// Returns true and moves over ASCII `word` when the input continues with it.
    #[inline]
    fn eat(&mut self, word: &str) -> bool {
        let end = self.byte.saturating_add(word.len());
        if self.input.as_bytes().get(self.byte..end) != Some(word.as_bytes()) {
            return false;
        }
        self.byte = end;
        true
    }

    /// Advances over consecutive ASCII whitespace bytes.
    #[inline]
    fn skip_white(&mut self) {
        let bytes = self.input.as_bytes();
        let mut i = self.byte;
        while i < bytes.len() && (BYTE_FLAGS[usize::from(bytes[i])] & FLAG_WHITE) != 0 {
            i += 1;
        }
        self.byte = i;
    }

    /// Advances until a byte has any flag in `mask` set, or EOF.
    #[inline]
    fn scan_until_mask(&mut self, mask: u8) {
        let bytes = self.input.as_bytes();
        let mut i = self.byte;
        while i < bytes.len() && (BYTE_FLAGS[usize::from(bytes[i])] & mask) == 0 {
            i += 1;
        }
        self.byte = i;
    }

    /// Advances until a byte has any flag in `mask` set, or EOF, returning the
    /// bitwise OR of `BYTE_FLAGS` across all consumed bytes (combined with `init_or`).
    #[inline]
    fn scan_until_mask_or(&mut self, mask: u8, mut or_flags: u8) -> u8 {
        let bytes = self.input.as_bytes();
        let mut i = self.byte;
        while i < bytes.len() {
            let f = BYTE_FLAGS[usize::from(bytes[i])];
            if (f & mask) != 0 {
                break;
            }
            or_flags |= f;
            i += 1;
        }
        self.byte = i;
        or_flags
    }

    /// Advances until `stop` or EOF. `stop` must be ASCII.
    #[inline]
    fn scan_until_byte(&mut self, stop: u8) {
        self.byte = find_byte(self.input.as_bytes(), self.byte, stop);
    }

    /// Advances until `stop1`, `stop2`, or EOF. Both bytes must be ASCII.
    #[inline]
    fn scan_until_two(&mut self, stop1: u8, stop2: u8) {
        self.byte = find_two_bytes(self.input.as_bytes(), self.byte, stop1, stop2);
    }

    #[inline]
    fn push_text_range(&mut self, range: std::ops::Range<usize>, start: usize) {
        if range.is_empty() {
            return;
        }
        if self.text.is_empty() {
            self.text_start = start;
        }
        self.text.push_range(self.input, &mut self.arena, range);
    }

    #[inline]
    fn push_text_char_ref(&mut self, char_ref: CharRef, start: usize) {
        if self.text.is_empty() {
            self.text_start = start;
        }
        self.text
            .push_char_ref(self.input, &mut self.arena, char_ref);
    }

    #[inline]
    fn flush_text(&mut self) {
        if self.text.is_empty() {
            return;
        }
        let start = self.text_start;
        let text = self.text.take_span(&self.arena, &mut self.wide_spans);
        self.tokens.push(CompactToken::new(
            CompactKind::Text,
            text,
            to_byte_span(start, self.byte),
            AttrRange::default(),
        ));
    }

    #[inline]
    fn push_token(&mut self, kind: CompactKind, text: TextSpan, attrs: AttrRange, start: usize) {
        self.flush_text();
        self.tokens.push(CompactToken::new(
            kind,
            text,
            to_byte_span(start, self.byte),
            attrs,
        ));
    }

    /// The data state: text, character references and the start of markup.
    fn data(&mut self) {
        let bytes = self.input.as_bytes();
        let len = bytes.len();
        while self.byte < len {
            let mark = self.byte;
            match bytes[mark] {
                b'&' => {
                    self.byte = mark + 1;
                    let decoded = self.char_ref(None, mark);
                    self.push_text_char_ref(decoded, mark);
                }
                b'<' => {
                    self.byte = mark + 1;
                    self.tag_open(mark);
                }
                _ => self.text_run(mark),
            }
        }
        self.flush_text();
    }

    /// Moves over text up to the next `&` or `<` and appends it.
    #[inline]
    fn text_run(&mut self, mark: usize) {
        let bytes = self.input.as_bytes();
        let end = find_two_bytes(bytes, mark + 1, b'<', b'&');
        self.byte = end;
        if self.text.is_empty() {
            let followed_by_tag = end == bytes.len()
                || (bytes[end] == b'<'
                    && match bytes.get(end + 1).copied() {
                        Some(b) if b.is_ascii_alphabetic() => true,
                        Some(b'/') => bytes.get(end + 2).is_some_and(u8::is_ascii_alphabetic),
                        _ => false,
                    });
            if followed_by_tag {
                let span = encode_span(mark, end - mark, false, &mut self.wide_spans);
                self.tokens.push(CompactToken::new(
                    CompactKind::Text,
                    span,
                    to_byte_span(mark, end),
                    AttrRange::default(),
                ));
                return;
            }
            self.text_start = mark;
            self.text = TextBuf::Slice(mark, end);
            return;
        }
        self.text.push_range(self.input, &mut self.arena, mark..end);
    }

    /// The input after `<`.
    #[inline]
    fn tag_open(&mut self, mark: usize) {
        let bytes = self.input.as_bytes();
        let Some(&b0) = bytes.get(self.byte) else {
            self.push_text_range(mark..self.byte, mark);
            return;
        };
        if b0.is_ascii_lowercase() {
            let name_start = self.byte;
            let mut p = name_start + 1;
            while p < bytes.len() && (bytes[p].is_ascii_lowercase() || bytes[p].is_ascii_digit()) {
                p += 1;
            }
            if p < bytes.len() {
                let bp = bytes[p];
                if bp == b'>' && (b0 != b's' || &bytes[name_start..p] != b"script") {
                    self.byte = p + 1;
                    let span = encode_span(name_start, p - name_start, false, &mut self.wide_spans);
                    self.push_token(CompactKind::Open, span, AttrRange::default(), mark);
                    return;
                }
                if (BYTE_FLAGS[usize::from(bp)] & FLAG_WHITE) != 0
                    && (b0 != b's' || &bytes[name_start..p] != b"script")
                {
                    let name_span =
                        encode_span(name_start, p - name_start, false, &mut self.wide_spans);
                    self.byte = p;
                    self.tag_after_name(mark, name_span, TagType::Normal, false);
                    return;
                }
            }
            let tag_type = if b0 == b's' && self.at_script() {
                TagType::Script
            } else {
                TagType::Normal
            };
            self.byte = name_start + 1;
            self.tag(mark, name_start, tag_type, false);
            return;
        }
        match b0 {
            b'/' => {
                self.byte += 1;
                self.close_tag_open(mark);
            }
            b'!' => {
                let bang_byte = self.byte;
                self.byte += 1;
                self.markup_declaration(mark, bang_byte);
            }
            b'>' => {
                self.byte += 1;
                self.push_text_range(mark..self.byte, mark);
            }
            b'?' => {
                let q_byte = self.byte;
                self.byte += 1;
                let next = self.head();
                if is_haskell_alpha(next) {
                    self.advance();
                    self.tag(mark, q_byte, TagType::Xml, false);
                } else {
                    self.push_text_range(mark..self.byte, mark);
                }
            }
            _ => {
                let head = self.head();
                if is_haskell_alpha(head) {
                    let tag_type = if matches!(b0, b's' | b'S') && self.at_script() {
                        TagType::Script
                    } else {
                        TagType::Normal
                    };
                    let name_start = self.byte;
                    self.advance();
                    self.tag(mark, name_start, tag_type, false);
                } else {
                    self.push_text_range(mark..self.byte, mark);
                }
            }
        }
    }

    /// Returns true when the input continues with `script` and the end of a tag name.
    fn at_script(&self) -> bool {
        // Only ASCII letters have the lower case of a letter of `script`.
        let bytes = self.input.as_bytes();
        if !bytes
            .get(self.byte..self.byte + 6)
            .is_some_and(|word| word.eq_ignore_ascii_case(b"script"))
        {
            return false;
        }
        match bytes.get(self.byte + 6) {
            None => true,
            Some(&b) => (BYTE_FLAGS[usize::from(b)] & (FLAG_NAME_END | FLAG_XML_Q)) != 0,
        }
    }

    /// The input after `</`.
    #[inline]
    fn close_tag_open(&mut self, mark: usize) {
        let bytes = self.input.as_bytes();
        if let Some(&b0) = bytes.get(self.byte)
            && b0.is_ascii_lowercase()
        {
            let name_start = self.byte;
            let mut p = name_start + 1;
            while p < bytes.len() && (bytes[p].is_ascii_lowercase() || bytes[p].is_ascii_digit()) {
                p += 1;
            }
            if p < bytes.len() && bytes[p] == b'>' {
                self.byte = p + 1;
                let span = encode_span(name_start, p - name_start, false, &mut self.wide_spans);
                self.push_token(CompactKind::Close, span, AttrRange::default(), mark);
                return;
            }
            self.byte = name_start + 1;
            self.tag(mark, name_start, TagType::Normal, true);
            return;
        }
        let head = self.head();
        if is_haskell_alpha(head) || head == '?' || head == '!' {
            let name_start = self.byte;
            self.advance();
            self.tag(mark, name_start, TagType::Normal, true);
        } else if head == '>' {
            self.byte += 1;
            self.push_text_range(mark..self.byte, mark);
        } else if self.eof() {
            self.push_text_range(mark..self.byte, mark);
        } else {
            self.bogus_comment(mark);
        }
    }

    /// The input after `<!`.
    fn markup_declaration(&mut self, mark: usize, bang_byte: usize) {
        if self.eat("--") {
            self.comment(mark);
            return;
        }
        let head = self.head();
        if is_haskell_alpha(head) {
            self.advance();
            self.tag(mark, bang_byte, TagType::Decl, false);
        } else if self.eat("[CDATA[") {
            self.cdata();
        } else {
            self.bogus_comment(mark);
        }
    }

    fn bogus_comment(&mut self, mark: usize) {
        let start = self.byte;
        self.scan_until_byte(b'>');
        let end = self.byte;
        if !self.eof() && self.head_byte() == b'>' {
            self.byte += 1;
        }
        let span = encode_span(start, end - start, false, &mut self.wide_spans);
        self.push_token(CompactKind::Comment, span, AttrRange::default(), mark);
    }

    fn cdata(&mut self) {
        while !self.eof() {
            if self.eat("]]>") {
                return;
            }
            let mark = self.byte;
            if self.head_byte() == b']' {
                self.byte += 1;
            } else {
                self.scan_until_byte(b']');
            }
            self.push_text_range(mark..self.byte, mark);
        }
    }

    /// The comment states of upstream, after `<!--`.
    fn comment(&mut self, mark: usize) {
        // Flush any buffered text before writing comment content into `self.arena`.
        self.flush_text();
        #[derive(Clone, Copy)]
        enum State {
            Start,
            StartDash,
            Comment,
            EndDash,
            End,
            EndBang,
            EndSpace,
        }
        let mut text = TextBuf::Empty;
        let mut state = State::Start;
        loop {
            if self.eof() {
                break;
            }
            if matches!(state, State::Comment) && self.head_byte() != b'-' {
                let start = self.byte;
                self.scan_until_byte(b'-');
                text.push_range(self.input, &mut self.arena, start..self.byte);
                continue;
            }
            let c_start = self.byte;
            let c = self.head();
            self.advance();
            let c_end = self.byte;
            state = match (state, c) {
                (State::Start, '-') => State::StartDash,
                (State::Start | State::StartDash, '>') => break,
                (State::Start, _) => {
                    text.push_range(self.input, &mut self.arena, c_start..c_end);
                    State::Comment
                }
                (State::StartDash | State::EndDash, '-') => State::End,
                (State::StartDash | State::EndDash, _) => {
                    text.push_range(self.input, &mut self.arena, (c_start - 1)..c_end);
                    State::Comment
                }
                (State::Comment, '-') => State::EndDash,
                (State::Comment, _) => {
                    text.push_range(self.input, &mut self.arena, c_start..c_end);
                    State::Comment
                }
                (State::End | State::EndBang | State::EndSpace, '>') => break,
                (State::End, '-') => {
                    text.push_char(self.input, &mut self.arena, '-');
                    State::End
                }
                (State::End, '!') => State::EndBang,
                (State::End, _) => {
                    text.push_range(self.input, &mut self.arena, (c_start - 2)..c_end);
                    if is_white(c) {
                        State::EndSpace
                    } else {
                        State::Comment
                    }
                }
                (State::EndBang, '-') => {
                    text.push_str(self.input, &mut self.arena, "--!");
                    State::EndDash
                }
                (State::EndBang, _) => {
                    text.push_str(self.input, &mut self.arena, "--!");
                    text.push_range(self.input, &mut self.arena, c_start..c_end);
                    State::Comment
                }
                (State::EndSpace, '-') => State::EndDash,
                (State::EndSpace, _) => {
                    text.push_range(self.input, &mut self.arena, c_start..c_end);
                    if is_white(c) {
                        State::EndSpace
                    } else {
                        State::Comment
                    }
                }
            };
        }
        let content = text.take_span(&self.arena, &mut self.wide_spans);
        self.push_token(CompactKind::Comment, content, AttrRange::default(), mark);
    }

    /// Reads the rest of a tag after the first character of its name.
    fn tag(&mut self, mark: usize, name_start: usize, tag_type: TagType, is_close: bool) {
        let bytes = self.input.as_bytes();
        let xml = tag_type == TagType::Xml;
        let name_mask = if xml {
            FLAG_NAME_END | FLAG_XML_Q
        } else {
            FLAG_NAME_END
        };
        let first_or = BYTE_FLAGS[usize::from(bytes[name_start])];
        let name_or = self.scan_until_mask_or(name_mask, first_or);
        let name_len = self.byte - name_start;
        let name_span = encode_span(name_start, name_len, false, &mut self.wide_spans);
        if self.all_canonical {
            match tag_type {
                TagType::Decl => {
                    let name = self.input.get(name_start..self.byte).unwrap_or("");
                    if name.as_bytes()[1..]
                        .iter()
                        .any(|&b| b >= 0x80 || b.is_ascii_lowercase())
                    {
                        self.all_canonical = false;
                    }
                }
                TagType::Xml => {
                    let name = self.input.get(name_start..self.byte).unwrap_or("");
                    if name
                        .bytes()
                        .any(|b| (BYTE_FLAGS[usize::from(b)] & FLAG_NON_CANONICAL) != 0)
                    {
                        self.all_canonical = false;
                    }
                }
                TagType::Normal | TagType::Script => {
                    if (name_or & FLAG_NON_CANONICAL) != 0 {
                        self.all_canonical = false;
                    }
                }
            }
        }
        // Fast path for attribute-less open and close tags ending immediately with `>`.
        if self.byte < bytes.len() && bytes[self.byte] == b'>' {
            self.byte += 1;
            if is_close {
                self.push_token(CompactKind::Close, name_span, AttrRange::default(), mark);
            } else {
                self.push_token(CompactKind::Open, name_span, AttrRange::default(), mark);
                if tag_type == TagType::Script {
                    self.script_body();
                }
            }
            return;
        }
        self.tag_after_name(mark, name_span, tag_type, is_close);
    }

    /// The content of a `script` element: text up to `</script`.
    fn script_body(&mut self) {
        let bytes = self.input.as_bytes();
        while self.byte < bytes.len() {
            if bytes[self.byte] == b'<' && bytes.get(self.byte + 1) == Some(&b'/') {
                let start = self.byte;
                self.byte += 2;
                let closes = self.at_script();
                self.byte = start;
                if closes {
                    return;
                }
            }
            let mark = self.byte;
            if bytes[mark] == b'<' {
                self.byte = mark + 1;
            } else {
                self.scan_until_byte(b'<');
            }
            self.push_text_range(mark..self.byte, mark);
        }
    }

    /// Reads a character reference after `&` and returns its decoded form.
    ///
    /// `quote` is the quote character of an attribute value, which ends a reference.
    fn char_ref(&mut self, quote: Option<char>, amp_start: usize) -> CharRef {
        if self.eof() {
            return CharRef::Verbatim(amp_start, self.byte);
        }
        let b = self.head_byte();
        if matches!(b, b'\t' | b'\n' | 0x0c | b' ' | b'<' | b'&')
            || quote.is_some_and(|q| q as u8 == b)
        {
            return CharRef::Verbatim(amp_start, self.byte);
        }
        if b == b'#' {
            let restart = self.byte;
            self.byte += 1;
            let hex = matches!(self.head_byte(), b'x' | b'X');
            if hex {
                self.byte += 1;
            }
            let radix = if hex { 16 } else { 10 };
            let mut value: u32 = 0;
            let mut digits = 0usize;
            while !self.eof() {
                let Some(digit) = char::from(self.head_byte()).to_digit(radix) else {
                    break;
                };
                value = value.saturating_mul(radix).saturating_add(digit);
                digits += 1;
                self.byte += 1;
            }
            if digits == 0 {
                self.byte = restart;
                return CharRef::Verbatim(amp_start, self.byte);
            }
            if !self.eof() && self.head_byte() == b';' {
                self.byte += 1;
            }
            // A Haskell `Text` cannot hold a surrogate: it stores U+FFFD.
            let c = match value {
                0xD800..=0xDFFF => char::REPLACEMENT_CHARACTER,
                _ => char::from_u32(value).unwrap_or('?'),
            };
            return CharRef::Char(c);
        }
        let head = self.head();
        if !is_haskell_alpha(head) {
            return CharRef::Verbatim(amp_start, self.byte);
        }
        let name_start = self.byte;
        let bytes = self.input.as_bytes();
        while self.byte < bytes.len() {
            let cur_b = bytes[self.byte];
            if cur_b < 0x80 {
                if (BYTE_FLAGS[usize::from(cur_b)] & FLAG_ENTITY_CHAR) == 0 {
                    break;
                }
                self.byte += 1;
            } else {
                let c = self.head();
                if !is_haskell_alphanum(c) {
                    break;
                }
                self.byte += c.len_utf8();
            }
        }
        if !self.eof() && self.head_byte() == b';' {
            self.byte += 1;
        }
        let name = self.input.get(name_start..self.byte).unwrap_or("");
        match name {
            "quot;" => return CharRef::Static("\""),
            "amp;" => return CharRef::Static("&"),
            "lt;" => return CharRef::Static("<"),
            "gt;" => return CharRef::Static(">"),
            "apos;" => return CharRef::Static("'"),
            "nbsp;" => return CharRef::Static("\u{a0}"),
            _ => {}
        }
        match named_entity(name) {
            Some(text) => CharRef::Static(text),
            None => CharRef::Verbatim(amp_start, self.byte),
        }
    }
}
