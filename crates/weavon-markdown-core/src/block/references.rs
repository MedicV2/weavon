use super::*;
use crate::tables::GRID_MARK;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

mod mmd;
mod resolve;

pub use mmd::mmd_label;
use mmd::{mmd_attr, mmd_key, mmd_pairs, mmd_pairs_start};

impl Parser {
    pub fn reference(&mut self, lines: &[Ln]) -> Option<usize> {
        let first = lines.first()?;
        if first.indent() > 3 {
            return None;
        }
        let s = first.t().trim_start_matches(SPACE);
        // A label can continue on the next line.
        let owned_joined: String;
        let (label, rest, mut used): (&str, &str, usize) = match bracket_label(s) {
            Some((label, rest)) => (label, rest, 1),
            None => {
                let next = lines
                    .get(1)
                    .filter(|l| s.starts_with('[') && !l.is_blank())?;
                owned_joined = format!("{s}\n{}", next.t());
                let (label, rest) = bracket_label(&owned_joined)?;
                if !label.contains('\n') {
                    return None;
                }
                (label, rest, 2)
            }
        };
        // A label that is a note key belongs to a note definition.
        if self.ext(Extension::Footnotes)
            && label
                .strip_prefix('^')
                .is_some_and(|key| !key.is_empty() && !key.contains(char::is_whitespace))
        {
            return None;
        }
        // Oracle probes: `[@x]: u`, `[see @x]: u` and `[\*@x]: u` are
        // citations.
        if self.ext(Extension::Citations) && self.is_citation_label(label) {
            return None;
        }
        let rest = rest.strip_prefix(':')?;
        let text: &str = if blank(rest) {
            // With no text on the next line, the destination is empty.
            if let Some(next) = lines.get(used).filter(|l| !l.is_blank()) {
                used += 1;
                next.t()
            } else {
                rest
            }
        } else {
            rest
        };
        let mut t = text.trim_matches(SPACE);
        if t.starts_with('[') || t.starts_with('\u{a0}') || t.ends_with('\u{a0}') {
            return None;
        }
        // MultiMarkdown `key=value` pairs after the destination and the
        // title, on this line and on the lines after it.
        let mut pairs = None;
        if self.ext(Extension::MmdLinkAttributes)
            && let Some(start) = mmd_pairs_start(t)
        {
            let (found, more) = mmd_pairs(t.get(start..)?, lines.get(used..).unwrap_or(&[]))?;
            pairs = Some(found);
            used += more;
            t = t.get(..start)?.trim_end_matches(SPACE);
        }
        let (url_str, after_raw) = self.reference_destination(t)?;
        let mut after: &str = after_raw.trim_matches(SPACE);
        if after.is_empty()
            && let Some(next) = lines.get(used)
            && !next.is_blank()
        {
            let nt = next.t().trim_matches(SPACE);
            if nt.starts_with(['"', '\'', '(']) && title_of_cow(nt).is_some_and(|(_, r)| blank(r)) {
                after = nt;
                used += 1;
            }
        }
        let (title, mut after): (Cow<'_, str>, &str) = match title_of_cow(after) {
            Some((title, rest)) => (title, rest.trim_matches(SPACE)),
            None => (Cow::Borrowed(""), after),
        };
        if pairs.is_none()
            && after.is_empty()
            && self.ext(Extension::MmdLinkAttributes)
            && let Some(next) = lines.get(used).filter(|l| !l.is_blank())
            && mmd_key(next.t().trim_start_matches(SPACE)).is_some()
        {
            let (found, more) = mmd_pairs("", lines.get(used..).unwrap_or(&[]))?;
            pairs = Some(found);
            used += more;
        }
        // Oracle probes: an attribute block can be alone on the next line.
        // Text after it makes the lines no definition.
        if pairs.is_none()
            && after.is_empty()
            && self.ext(Extension::LinkAttributes)
            && let Some(next) = lines.get(used).filter(|l| !l.is_blank())
            && let nt = next.t().trim_matches(SPACE)
            && nt.starts_with('{')
            && let Some((_, len)) = self.attr_prefix(nt)
        {
            if len != nt.len() {
                return None;
            }
            after = nt;
            used += 1;
        }
        let attr = if let Some(pairs) = pairs {
            if !after.is_empty() {
                return None;
            }
            mmd_attr(pairs)
        } else if after.is_empty() {
            Attr::default()
        } else if self.ext(Extension::LinkAttributes) && after.starts_with('{') {
            self.parse_attr(after)?
        } else {
            return None;
        };
        let key = normalize_key(label);
        let target = self.reference_target(url_str, title);
        if self
            .refs
            .get(&key)
            .is_some_and(|old| old.0 != target || old.1 != attr)
        {
            let pos = self.pos(first.n);
            self.warn(LogMessage::DuplicateLinkReference(
                weavon_ast::join_text!("[", label, "]").into(),
                pos,
            ));
        }
        self.longest_key = self.longest_key.max(key.chars().count());
        self.refs.insert(key, (target, attr));
        Some(used)
    }

    fn reference_destination<'t>(&self, t: &'t str) -> Option<(&'t str, &'t str)> {
        let has_attributes = self.ext(Extension::LinkAttributes);
        let attr_only = has_attributes && t.starts_with('{') && self.parse_attr(t).is_some();
        if attr_only || title_of_cow(t).is_some_and(|(_, rest)| blank(rest)) {
            return Some(("", t));
        }
        if let Some(inner) = t.strip_prefix('<')
            && let Some(close) = inner.find('>')
        {
            return Some((inner.get(..close)?, inner.get(close + 1..)?));
        }
        // The destination can contain spaces. It ends where a title or
        // attributes start after white space.
        // A title ends at the end of the text, so only an opening mark
        // that pairs with the last character can start it.
        let trimmed_t = t.trim_end_matches(SPACE);
        let last_b = trimmed_t.as_bytes().last().copied().unwrap_or(0);
        let t_bytes = t.as_bytes();
        let mut end = t.len();
        for (i, &b) in t_bytes.iter().enumerate() {
            if i == 0 || !matches!(b, b'"' | b'\'' | b'(' | b'{') {
                continue;
            }
            let pairs_ok = last_b == b'}'
                || match b {
                    b'"' => last_b == b'"',
                    b'\'' => last_b == b'\'',
                    b'(' => last_b == b')',
                    _ => false,
                };
            if !pairs_ok {
                continue;
            }
            let prev_ws = if t_bytes.copy_at(i - 1) < 0x80 {
                t_bytes[i - 1] == b' ' || (0x09..=0x0D).contains(&t_bytes[i - 1])
            } else {
                t.get(..i).is_some_and(|b| b.ends_with(char::is_whitespace))
            };
            if !prev_ws {
                continue;
            }
            let tail = t.get(i..).unwrap_or("");
            if title_of_cow(tail).is_some_and(|(_, r)| {
                let r = r.trim_matches(SPACE);
                r.is_empty() || r.starts_with('{')
            }) || (has_attributes
                && b == b'{'
                && self.parse_attr(tail.trim_matches(SPACE)).is_some())
            {
                end = i;
                break;
            }
        }
        let destination = t.get(..end)?.trim_end_matches(SPACE);
        // A closed title or attribute group in the middle of the
        // destination makes the line no definition.
        if self.has_inner_title(t, end) {
            return None;
        }
        Some((destination, t.get(end..)?))
    }

    fn reference_target(&self, url_str: &str, title: Cow<'_, str>) -> Target {
        let url_fast = url_str.as_bytes().iter().all(|&b| {
            b > b' '
                && b < 0x7F
                && !matches!(
                    b,
                    b'\\'
                        | b'&'
                        | b'<'
                        | b'>'
                        | b'|'
                        | b'"'
                        | b'{'
                        | b'}'
                        | b'['
                        | b']'
                        | b'^'
                        | b'`'
                )
        });
        let url = if url_fast {
            text_from(url_str)
        } else {
            let unescaped_url = crate::inline::unescape_cow(url_str);
            let decoded_url = crate::inline::decode_entities_cow(&unescaped_url);
            escape_uri(&decoded_url)
        };
        let url = if self.ext(Extension::RebaseRelativePaths) {
            rebase_target(url, self.source_directory())
        } else {
            url
        };
        let title = if title.as_bytes().contains(&b'&') {
            crate::inline::decode_entities_cow(&title)
        } else {
            title
        };
        Target::new(url, title.as_ref())
    }

    /// Tells whether a title (`"t"`, `'t'`, `(t)`) or attributes (`{.c}`)
    /// start after white space in `text`, not after `end`, and more text
    /// follows them. Such a line is no reference definition.
    fn has_inner_title(&self, text: &str, end: usize) -> bool {
        let bytes = text.as_bytes();
        let before_end = &bytes[..end.min(bytes.len())];
        let has_in_prefix = before_end
            .iter()
            .any(|&b| matches!(b, b'"' | b'\'' | b'(' | b'{'));
        if !has_in_prefix {
            let Some(&open) = bytes.get(end) else {
                return false;
            };
            let close = match open {
                b'"' => b'"',
                b'\'' => b'\'',
                b'(' => b')',
                b'{' => b'}',
                _ => return false,
            };
            if end == 0 {
                return false;
            }
            let prev_ws = if bytes[end - 1] < 0x80 {
                bytes[end - 1] == b' ' || (0x09..=0x0D).contains(&bytes[end - 1])
            } else {
                text.get(..end)
                    .is_some_and(|b| b.ends_with(char::is_whitespace))
            };
            if !prev_ws {
                return false;
            }
            let Some(rel) = bytes[end + 1..].iter().position(|&b| b == close) else {
                return false;
            };
            let group_end = end + 1 + rel + 1;
            let after = text.get(group_end..).unwrap_or("");
            return after.starts_with(char::is_whitespace)
                && !after.trim_matches(SPACE).is_empty()
                && !after.trim_start_matches(SPACE).starts_with('{')
                && (open != b'{'
                    || self
                        .parse_attr(text.get(end..group_end).unwrap_or(""))
                        .is_some());
        }
        // For each closing character: the start of the last search and the
        // closer that it found. A later search finds the same closer while
        // it does not start past it.
        let mut searches: [Option<(usize, Option<usize>)>; 4] = [None; 4];
        let limit = end.saturating_add(1).min(bytes.len());
        for (i, &open) in bytes[..limit].iter().enumerate() {
            let (close, slot) = match open {
                b'"' => (b'"', 0),
                b'\'' => (b'\'', 1),
                b'(' => (b')', 2),
                b'{' => (b'}', 3),
                _ => continue,
            };
            if i == 0 {
                continue;
            }
            let prev_ws = if bytes.copy_at(i - 1) < 0x80 {
                bytes[i - 1] == b' ' || (0x09..=0x0D).contains(&bytes[i - 1])
            } else {
                text.get(..i)
                    .is_some_and(|b| b.ends_with(char::is_whitespace))
            };
            if !prev_ws {
                continue;
            }
            let from = i + 1;
            let found = match searches[slot] {
                Some((start, found)) if from >= start && found.is_none_or(|k| k >= from) => found,
                _ => {
                    let found = bytes
                        .get(from..)
                        .and_then(|rest| rest.iter().position(|&b| b == close))
                        .map(|k| from + k);
                    searches[slot] = Some((from, found));
                    found
                }
            };
            let Some(k) = found else {
                continue;
            };
            let group_end = k + 1;
            let after = text.get(group_end..).unwrap_or("");
            if after.starts_with(char::is_whitespace)
                && !after.trim_matches(SPACE).is_empty()
                && !after.trim_start_matches(SPACE).starts_with('{')
                && (open != b'{'
                    || self
                        .parse_attr(text.get(i..group_end).unwrap_or(""))
                        .is_some())
            {
                return true;
            }
        }
        false
    }

    pub fn note_definition(&mut self, lines: &[Ln]) -> Result<Option<usize>> {
        if !self.ext(Extension::Footnotes) {
            return Ok(None);
        }
        let Some(first) = lines.first() else {
            return Ok(None);
        };
        if first.indent() > 3 {
            return Ok(None);
        }
        let s = first.t().trim_start_matches(SPACE);
        let Some((label, rest)) = bracket_label(s) else {
            return Ok(None);
        };
        let Some(key) = label.strip_prefix('^') else {
            return Ok(None);
        };
        let Some(rest) = rest.strip_prefix(':') else {
            return Ok(None);
        };
        if key.is_empty() || key.contains(char::is_whitespace) {
            return Ok(None);
        }
        // The first line keeps the spaces after the colon, less an indent
        // of four, so that a heading mark there is no heading.
        let first_text = rest.strip_prefix("    ").unwrap_or(rest);
        let mut inner = self.take_ln_buf();
        inner.push(first.tail(first_text, first.n));
        let mut j = 1;
        let mut prev_blank = false;
        while let Some(line) = lines.get(j) {
            crate::step(1);
            if line.is_blank() {
                inner.push(line.as_empty());
                prev_blank = true;
                j += 1;
                continue;
            }
            if line.indent() >= 4 {
                inner.push(line.dedent(4));
                prev_blank = false;
                j += 1;
                continue;
            }
            if prev_blank {
                break;
            }
            if bracket_label(line.t().trim_start_matches(SPACE))
                .is_some_and(|(l, r)| l.starts_with('^') && r.starts_with(':'))
            {
                break;
            }
            inner.push(line.clone());
            j += 1;
        }
        let bytes = inner.iter().fold(0u64, |sum, line| {
            sum.saturating_add(line.t().len() as u64 + 1)
        });
        let single_content_line = !inner.is_empty() && inner[1..].iter().all(|l| l.is_blank());
        let note_body = if single_content_line
            && !inner[0].is_blank()
            && inner[0].indent() < 4
            && !self.ext(Extension::LiterateHaskell)
            && {
                let t = inner[0].t();
                let trimmed = t.trim_start_matches(SPACE);
                let b0 = trimmed.as_bytes().first().copied().unwrap_or(0);
                b0.is_ascii_alphabetic()
                    && !t.contains('|')
                    && self.marker(t, None).is_none()
                    && self.can_parse_eagerly(trimmed)
            } {
            let trimmed = inner[0].t().trim_start_matches(SPACE);
            let src_base = inner[0].src.as_ptr() as usize;
            let t_ptr = trimmed.as_ptr() as usize;
            if t_ptr >= src_base && t_ptr + trimmed.len() <= src_base + inner[0].src.len() {
                let start = t_ptr - src_base;
                let end = start + trimmed.len();
                let src = Rc::clone(&inner[0].src);
                self.put_ln_buf(inner);
                NoteBody::PlainLine(src, start, end)
            } else {
                let saved = std::mem::replace(&mut self.in_list, false);
                let blocks = self.blocks_open(&inner, true);
                self.in_list = saved;
                self.put_ln_buf(inner);
                NoteBody::Blocks(blocks?)
            }
        } else {
            let saved = std::mem::replace(&mut self.in_list, false);
            let blocks = self.blocks_open(&inner, true);
            self.in_list = saved;
            self.put_ln_buf(inner);
            NoteBody::Blocks(blocks?)
        };
        let key: Rc<str> = Rc::from(key);
        if self.notes.contains_key(&key) {
            let pos = self.pos(first.n);
            self.warn(LogMessage::DuplicateNoteReference(
                text_from(key.as_ref()),
                pos,
            ));
        }
        self.note_pos.push((Rc::clone(&key), self.pos(first.n)));
        self.notes.insert(key, (note_body, bytes));
        Ok(Some(j))
    }
}

/// Splits `text` into words, with one space for each run of white space.
pub fn words(text: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    for (k, word) in text.split(SPACE).enumerate() {
        if k > 0 && out.last() != Some(&Inline::Space) {
            out.push(Inline::Space);
        }
        if !word.is_empty() {
            out.push(Inline::Str(word.into_text()));
        }
    }
    out
}

pub fn source_directory(source: &str) -> &str {
    source.rsplit_once('/').map_or(
        "",
        |(directory, _)| {
            if directory.is_empty() { "/" } else { directory }
        },
    )
}

pub fn rebase_target(target: Text, directory: &str) -> Text {
    if directory.is_empty()
        || target.is_empty()
        || target.starts_with(['#', '/'])
        || target
            .split('/')
            .next()
            .is_some_and(|head| head.contains(':'))
    {
        return target;
    }
    let dir = directory.trim_end_matches('/');
    let mut out = Text::with_capacity(dir.len() + 1 + target.len());
    out.push_str(dir);
    out.push('/');
    out.push_str(&target);
    out
}

/// Returns the label inside `[...]` at the start of `s` and the text after `]`.
fn bracket_label(s: &str) -> Option<(&str, &str)> {
    let inner = s.strip_prefix('[')?;
    let bytes = inner.as_bytes();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 1;
                if i < bytes.len() {
                    i += inner.at(i..).chars().next().map_or(1, char::len_utf8);
                }
            }
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' if depth == 0 => return Some((&inner[..i], inner.at(i + 1..))),
            b']' => {
                depth -= 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// Parses a link title at the start of `s`, borrowing when no backslash escapes appear.
fn title_of_cow(s: &str) -> Option<(Cow<'_, str>, &str)> {
    let bytes = s.as_bytes();
    let close = match *bytes.first()? {
        b'"' => b'"',
        b'\'' => b'\'',
        b'(' => b')',
        _ => return None,
    };
    let inner = s.at(1..);
    let ib = inner.as_bytes();
    let mut last = None;
    let mut i = 0usize;
    while i < ib.len() {
        let b = ib[i];
        if b == b'\\' {
            i += 1;
            if i < ib.len() {
                i += inner.at(i..).chars().next().map_or(1, char::len_utf8);
            }
            continue;
        }
        if b == close {
            let after = inner.at(i + 1..);
            if blank(after) || after.trim_start_matches(SPACE).starts_with('{') {
                last = Some(i);
            }
        }
        i += 1;
    }
    let end = last?;
    let title = crate::inline::unescape_cow(inner.at(..end));
    Some((title, inner.at(end + 1..)))
}

/// Parses a link title at the start of `s` and returns it with the text after it.
pub fn title_of(s: &str) -> Option<(Text, &str)> {
    let (title, rest) = title_of_cow(s)?;
    Some((text_from(title.as_ref()), rest))
}

/// Normalizes a reference label into `out`: lowercase, with runs of white space as one space.
pub fn normalize_key_into(label: &str, out: &mut Text) {
    out.clear();
    if label.is_ascii() {
        let mut buf = [0u8; 128];
        let mut n = 0usize;
        let mut has_output = false;
        let mut need_space = false;
        for &b in label.as_bytes() {
            if b <= b' ' && matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C) {
                if has_output {
                    need_space = true;
                }
            } else {
                if need_space {
                    if n == buf.len() {
                        if let Ok(s) = std::str::from_utf8(&buf[..n]) {
                            out.push_str(s);
                        }
                        n = 0;
                    }
                    *buf.at_mut(n) = b' ';
                    n += 1;
                    need_space = false;
                }
                if n == buf.len() {
                    if let Ok(s) = std::str::from_utf8(&buf[..n]) {
                        out.push_str(s);
                    }
                    n = 0;
                }
                *buf.at_mut(n) = b.to_ascii_lowercase();
                n += 1;
                has_output = true;
            }
        }
        if n > 0
            && let Ok(s) = std::str::from_utf8(buf.at(..n))
        {
            out.push_str(s);
        }
        return;
    }
    let mut need_space = false;
    for c in label.chars() {
        if c.is_whitespace() {
            if !out.is_empty() {
                need_space = true;
            }
        } else {
            if need_space {
                out.push(' ');
                need_space = false;
            }
            if c.is_ascii() {
                out.push(c.to_ascii_lowercase());
            } else {
                for lc in c.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
}

/// Normalizes a reference label: lowercase, with runs of white space as one space.
pub fn normalize_key(label: &str) -> Text {
    let mut out = Text::with_capacity(label.len());
    normalize_key_into(label, &mut out);
    out
}

/// Escapes the characters of a URL that Pandoc escapes, borrowing when unchanged.
pub fn escape_uri_cow(url: &str) -> Cow<'_, str> {
    let needs_escape = url.chars().any(|c| {
        c.is_whitespace() || matches!(c, '<' | '>' | '|' | '"' | '{' | '}' | '[' | ']' | '^' | '`')
    });
    if !needs_escape {
        return Cow::Borrowed(url);
    }
    Cow::Owned(escape_uri(url).into_string())
}

/// Escapes the characters of a URL that Pandoc escapes.
pub fn escape_uri(url: &str) -> Text {
    let needs_escape = url.chars().any(|c| {
        c.is_whitespace() || matches!(c, '<' | '>' | '|' | '"' | '{' | '}' | '[' | ']' | '^' | '`')
    });
    if !needs_escape {
        return text_from(url);
    }
    let mut out = Text::with_capacity(url.len() + 8);
    for c in url.chars() {
        if c.is_whitespace()
            || matches!(c, '<' | '>' | '|' | '"' | '{' | '}' | '[' | ']' | '^' | '`')
        {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(char::from(HEX[usize::from(b >> 4)]));
                out.push(char::from(HEX[usize::from(b & 0x0f)]));
            }
        } else {
            out.push(c);
        }
    }
    out
}
