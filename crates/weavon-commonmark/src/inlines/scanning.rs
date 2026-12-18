use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Format, Inline, Target, Text};
use weavon_core::shared::{IntoText, text_from};

use super::links::{CharClass, classify};
use super::{Kind, Node, Parser, Run, delim_spec, is_word_char};
use crate::scan::{
    is_ascii_punct, scan_email_autolink, scan_entity, scan_html_tag, scan_uri_autolink,
};
use weavon_commonmark_cold::cold_helpers::{
    format_dashes, scan_emoji_at, scan_math_span, scan_raw_attribute,
};

impl<'a, 'e> Parser<'a, 'e> {
    pub(super) fn node_depth(&self, index: usize) -> usize {
        match self.nodes.get(index) {
            Some(Node {
                kind: Kind::Inline(_, d) | Kind::Many(_, d),
                ..
            }) => *d,
            _ => 0,
        }
    }

    pub(super) fn run(&mut self) {
        let fast_plain = self.positions.is_none() && !self.has_dot;
        let special = &self.env.config.special;
        while self.pos < self.s.len() {
            crate::steps::add(1);
            self.token_start = self.pos;
            if fast_plain && !special[usize::from(self.s[self.pos])] {
                let start = self.pos;
                self.pos += 1;
                self.plain_run();
                self.append_slice(start, self.pos);
                continue;
            }
            if !self.parse_one() {
                let start = self.pos;
                self.pos += self.char_at(self.pos).map_or(1, char::len_utf8);
                if fast_plain {
                    self.plain_run();
                } else {
                    let word = self.char_at(start).is_some_and(is_word_char);
                    while self.pos < self.s.len()
                        && !self.is_special(self.pos)
                        && (self.positions.is_none()
                            || word && self.char_at(self.pos).is_some_and(is_word_char))
                    {
                        crate::steps::add(1);
                        self.pos += self.char_at(self.pos).map_or(1, char::len_utf8);
                    }
                }
                self.append_slice(start, self.pos);
            }
        }
    }

    /// Moves over plain text and over each run of spaces in it that does
    /// not end the line. `parse_one` makes such a run text of the same
    /// node, so one slice holds them all. Without `autolink` each special
    /// character is ASCII, so the byte scan stops at a character boundary.
    fn plain_run(&mut self) {
        let s = self.s;
        let len = s.len();
        let special = &self.env.config.special;
        let mut pos = self.pos;
        loop {
            let run_start = pos;
            while pos < len && !special[usize::from(s[pos])] {
                pos += 1;
            }
            crate::steps::add((pos - run_start) as u64);
            if pos >= len {
                self.pos = pos;
                return;
            }
            match s[pos] {
                b' ' => {
                    if pos + 1 < len && s[pos + 1] != b' ' && s[pos + 1] != b'\n' {
                        crate::steps::add(1);
                        pos += 1;
                        continue;
                    }
                    let sp_start = pos;
                    while pos < len && s[pos] == b' ' {
                        pos += 1;
                    }
                    if pos < len && s[pos] == b'\n' {
                        self.pos = sp_start;
                        return;
                    }
                    crate::steps::add((pos - sp_start) as u64);
                }
                b'.' if !(pos + 2 < len && s.copy_at(pos + 1) == b'.' && s[pos + 2] == b'.') => {
                    crate::steps::add(1);
                    pos += 1;
                }
                b'-' if !(pos + 1 < len && s[pos + 1] == b'-') => {
                    crate::steps::add(1);
                    pos += 1;
                }
                _ => {
                    self.pos = pos;
                    return;
                }
            }
        }
    }

    fn is_special(&self, pos: usize) -> bool {
        let c = self.config();
        if c.special.get(usize::from(self.byte(pos))) == Some(&true) {
            return true;
        }
        c.autolink && {
            let here = self.char_at(pos);
            matches!(here, Some('.' | '-' | '+'))
                || (here.is_some_and(is_word_char)
                    && !self.char_before(pos).is_some_and(is_word_char))
        }
    }

    /// Tries the parser for the character at the position. Returns `false` when
    /// the character is plain text.
    fn parse_one(&mut self) -> bool {
        let b = self.peek();
        match b {
            b'\n' => {
                self.parse_newline();
                true
            }
            b' ' | b'\t' if b == b' ' || self.positions.is_some() => {
                let start = self.pos;
                while self.peek() == b' ' || self.positions.is_some() && self.peek() == b'\t' {
                    self.pos += 1;
                }
                if self.peek() == b'\n' {
                    let hard = self.pos - start >= 2;
                    self.pos += 1;
                    self.append_inline(if hard || self.config().hard_line_breaks {
                        Inline::LineBreak
                    } else {
                        Inline::SoftBreak
                    });
                } else {
                    self.append_slice(start, self.pos);
                }
                true
            }
            b'\\' => {
                self.parse_backslash();
                true
            }
            b'`' => {
                self.parse_backticks();
                true
            }
            b'[' => self.parse_open_bracket(),
            b']' => {
                self.close_bracket();
                true
            }
            b'!' => {
                let wiki = self.config().wiki_after || self.config().wiki_before;
                if self.byte(self.pos + 1) == b'['
                    && !(wiki && self.byte(self.pos + 2) == b'[')
                    && !(self.config().footnotes && self.note_label_at(self.pos + 1).is_some())
                {
                    self.pos += 2;
                    let node = self.append(Kind::Bracket("!["));
                    self.push_bracket(node, true, self.pos);
                } else {
                    self.pos += 1;
                    self.append_text("!");
                }
                true
            }
            b'<' => {
                self.parse_lt();
                true
            }
            b'&' => {
                match scan_entity(self.s, self.pos) {
                    Some((end, text)) => {
                        self.pos = end;
                        // An entity is one token for attributes.
                        self.append(Kind::Token(Text::from(text)));
                    }
                    None => {
                        self.pos += 1;
                        self.append_text("&");
                    }
                }
                true
            }
            b'_' if self.config().autolink && self.parse_bare_autolink() => true,
            b'*' | b'_' | b'~' | b'^' | b'\'' | b'"' => self.parse_delims(b),
            b'.' if self.config().smart => {
                if self.s.get(self.pos..self.pos + 3) == Some(b"...") {
                    self.pos += 3;
                    self.append_text("\u{2026}");
                    true
                } else {
                    false
                }
            }
            b'-' if self.config().smart => self.parse_dashes(),
            b'$' => self.parse_math(),
            b':' if self.config().emoji => self.parse_emoji() || self.parse_bare_autolink(),
            b'{' if self.config().attributes => {
                let Some((end, pairs)) = crate::attrs::parse_attributes(self.text, self.pos) else {
                    return false;
                };
                self.pos = end;
                self.split_last_token();
                if self.tail.is_some() {
                    self.append(Kind::Attrs(Box::new(pairs)));
                }
                true
            }
            _ if self.config().autolink => self.parse_bare_autolink(),
            _ => false,
        }
    }

    fn parse_newline(&mut self) {
        self.pos += 1;
        let hard = self.config().hard_line_breaks;
        self.append_inline(if hard {
            Inline::LineBreak
        } else {
            Inline::SoftBreak
        });
    }

    fn parse_backslash(&mut self) {
        let next = self.byte(self.pos + 1);
        if next == b'\n' {
            self.pos += 2;
            self.append_inline(Inline::LineBreak);
        } else if is_ascii_punct(next) {
            self.pos += 2;
            let mut s = weavon_ast::Text::default();
            s.push(next as char);
            self.append_inline(Inline::Str(s));
        } else {
            self.pos += 1;
            self.append_text("\\");
        }
    }

    fn backtick_closer(&mut self, len: usize, after: usize) -> Option<usize> {
        if self.backtick_runs.is_none() {
            // Fast bounded scan for common short code spans before allocating
            // and sorting the full paragraph backtick-run index.
            let s = self.s;
            let limit = (after + 128).min(s.len());
            let mut k = after;
            while k < limit {
                let Some(rel) = s[k..limit].iter().position(|&b| b == b'`') else {
                    crate::steps::add((limit - k) as u64);
                    break;
                };
                let start = k + rel;
                let mut end = start + 1;
                while end < s.len() && s[end] == b'`' {
                    end += 1;
                }
                crate::steps::add((end - k) as u64);
                if end - start == len {
                    return Some(start);
                }
                k = end;
            }
            if limit == s.len() {
                return None;
            }
            // The runs as (length, start), sorted: the runs of one length are
            // next to each other, in source order.
            let mut runs: Vec<(usize, usize)> = Vec::new();
            let mut p = 0;
            while p < self.s.len() {
                let Some(rel) = self.s[p..].iter().position(|&b| b == b'`') else {
                    crate::steps::add((self.s.len() - p) as u64);
                    break;
                };
                let start = p + rel;
                let mut end = start + 1;
                while end < self.s.len() && self.s[end] == b'`' {
                    end += 1;
                }
                crate::steps::add((end - p) as u64);
                runs.push((end - start, start));
                p = end;
            }
            weavon_ast::SortCold::sort_cold(runs.as_mut_slice());
            self.backtick_runs = Some(runs);
        }
        let runs = self.backtick_runs.as_ref()?;
        let index = runs.partition_point(|&run| run < (len, after));
        runs.get(index)
            .filter(|&&(run_len, _)| run_len == len)
            .map(|&(_, start)| start)
    }

    fn parse_backticks(&mut self) {
        let start = self.pos;
        while self.peek() == b'`' {
            self.pos += 1;
        }
        let len = self.pos - start;
        match self.backtick_closer(len, self.pos) {
            Some(close) => {
                let raw = self.slice(self.pos, close);
                self.pos = close + len;
                if self.config().raw_attribute
                    && let Some((end, format)) = scan_raw_attribute(self.text, self.pos)
                {
                    self.pos = end;
                    let raw = self.config().raw_text(&format, raw);
                    self.append_inline(Inline::raw_inline(Format::new(format), raw));
                    return;
                }
                let code = normalize_code(raw);
                self.append_inline(Inline::code(Attr::default(), code));
            }
            None => {
                let ticks = text_from(self.slice(start, self.pos));
                self.append(Kind::Token(ticks));
            }
        }
    }

    fn parse_lt(&mut self) {
        let start = self.pos;
        if let Some(end) = scan_uri_autolink(self.s, start + 1) {
            let url = self.slice(start + 1, end);
            let url_text = text_from(url);
            let target = Target::new(url_text.clone(), "");
            self.pos = end + 1;
            self.append_inline(Inline::link(
                Attr::default(),
                vec![Inline::Str(url_text)],
                target,
            ));
            return;
        }
        if let Some(end) = scan_email_autolink(self.s, start + 1) {
            let email = self.slice(start + 1, end);
            let email_text = text_from(email);
            let mut url = Text::with_capacity(7 + email.len());
            url.push_str("mailto:");
            url.push_str(email);
            self.pos = end + 1;
            self.append_inline(Inline::link(
                Attr::default(),
                vec![Inline::Str(email_text)],
                Target::new(url, ""),
            ));
            return;
        }
        if let Some(end) = scan_html_tag(self.s, start, &mut self.memo) {
            let raw = self.config().raw_text("html", self.slice(start, end));
            self.pos = end;
            self.append_inline(Inline::raw_inline(Format::new("html"), raw));
            return;
        }
        self.pos += 1;
        self.append_text("<");
    }

    fn parse_delims(&mut self, ch: u8) -> bool {
        let Some(spec) = delim_spec(self.config(), ch) else {
            return false;
        };
        let start = self.pos;
        while self.peek() == ch {
            self.pos += 1;
        }
        let count = self.pos - start;
        let before = classify(self.char_before(start));
        let after = classify(self.char_at(self.pos));
        let preceded_ws = before == CharClass::Space;
        let followed_ws = after == CharClass::Space;
        let preceded_punct = !spec.ignore_punct && before == CharClass::Symbol;
        let followed_punct = !spec.ignore_punct && !followed_ws && after != CharClass::Word;
        let left = !followed_ws && (!followed_punct || preceded_ws || preceded_punct);
        let right = !preceded_ws && (!preceded_punct || followed_ws || followed_punct);
        let can_open = left
            && (spec.intraword || !right || preceded_punct)
            && !(ch == b'\'' && self.bracket_end == Some(start));
        let can_close = right && (spec.intraword || !left || followed_punct);
        self.has_delims = true;
        self.append(Kind::Delim(Run {
            ch,
            count,
            orig: count,
            can_open,
            can_close,
            spec,
        }));
        true
    }

    fn parse_dashes(&mut self) -> bool {
        let start = self.pos;
        while self.peek() == b'-' {
            self.pos += 1;
        }
        let n = self.pos - start;
        if n < 2 {
            self.pos = start;
            return false;
        }
        self.append_owned_text(format_dashes(n));
        true
    }

    fn parse_math(&mut self) -> bool {
        if !self.config().math_dollars {
            return false;
        }
        let Some((end, kind, content)) =
            scan_math_span(self.text, self.pos, self.config().math_gfm)
        else {
            return false;
        };
        self.pos = end;
        self.append_inline(Inline::Math(kind, content));
        true
    }

    fn parse_emoji(&mut self) -> bool {
        let Some((end, alias, emoji)) = scan_emoji_at(self.text, self.pos) else {
            return false;
        };
        self.pos = end;
        self.append_inline(Inline::span(
            Attr::new(
                "",
                vec!["emoji".into()],
                vec![("data-emoji".into(), alias.into_text())],
            ),
            crate::builder::text(emoji),
        ));
        true
    }
}

/// Normalizes the content of a code span: line endings become spaces, and one
/// space is removed from each end when both ends have one.
fn normalize_code(raw: &str) -> weavon_ast::Text {
    if !raw.contains(['\n', '\r']) {
        let trimmed = if raw.len() >= 2
            && raw.starts_with(' ')
            && raw.ends_with(' ')
            && !raw.bytes().all(|b| b == b' ')
        {
            raw.get(1..raw.len() - 1).unwrap_or("")
        } else {
            raw
        };
        return text_from(trimmed);
    }
    let mut text = weavon_ast::Text::default();
    for c in raw.chars() {
        text.push(if c == '\n' || c == '\r' { ' ' } else { c });
    }
    if text.len() >= 2
        && text.starts_with(' ')
        && text.ends_with(' ')
        && !text.bytes().all(|b| b == b' ')
    {
        text_from(text.get(1..text.len() - 1).unwrap_or(""))
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon_commonmark_cold::cold_helpers::strip_math_ticks;

    #[test]
    fn math_ticks() {
        assert_eq!(strip_math_ticks("``".into()), "``");
        assert_eq!(strip_math_ticks("``a`b``".into()), "a`b");
        assert_eq!(strip_math_ticks("` `".into()), " ");
        assert_eq!(strip_math_ticks("`a".into()), "`a");
    }

    #[test]
    fn code_normalization() {
        assert_eq!(normalize_code(" a "), "a");
        assert_eq!(normalize_code("  "), "  ");
        assert_eq!(normalize_code("a\nb"), "a b");
        assert_eq!(normalize_code(" a"), " a");
    }
}
