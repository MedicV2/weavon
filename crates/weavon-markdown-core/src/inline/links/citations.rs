use super::*;
use weavon_core::shared::{IntoText, text_from};

/// Splits the text of a bracketed citation at each `;` that does not end an
/// HTML character reference.
pub fn split_citations(label: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    for (i, c) in label.char_indices() {
        if c != ';' {
            continue;
        }
        let before = label.get(start..i).unwrap_or("");
        let is_entity = before.rfind('&').is_some_and(|amp| {
            let name = before.get(amp + 1..).unwrap_or("");
            !name.is_empty()
                && name.len() <= 32
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '#')
                && entity_at(&weavon_ast::join_text!("&", name, ";")).is_some()
        });
        if !is_entity {
            parts.push(before);
            start = i + 1;
        }
    }
    parts.push(label.get(start..).unwrap_or(""));
    parts
}

/// Returns the citation key at the start of `s` (which starts with `@`) and the byte length used.
pub fn cite_key(s: &str) -> Option<(Text, usize)> {
    let rest = s.strip_prefix('@')?;
    if let Some(inner) = rest.strip_prefix('{') {
        let close = inner.find('}')?;
        let key = inner.get(..close)?;
        if key.is_empty() || key.contains(char::is_whitespace) {
            return None;
        }
        return Some((text_from(key), close + 3));
    }
    let bytes = rest.as_bytes();
    let &b0 = bytes.first()?;
    if b0 < 0x80 {
        if !(b0.is_ascii_alphanumeric() || b0 == b'_' || b0 == b'*') {
            return None;
        }
        let mut len = 1usize;
        let mut i = 1usize;
        while i < bytes.len() {
            let b = bytes[i];
            if b >= 0x80 {
                // Non-ASCII continuation; fall back to full char iterator.
                return cite_key_unicode(rest);
            }
            if b.is_ascii_alphanumeric() || b == b'_' {
                len = i + 1;
                i += 1;
            } else if matches!(
                b,
                b':' | b'.'
                    | b'#'
                    | b'$'
                    | b'%'
                    | b'&'
                    | b'-'
                    | b'+'
                    | b'?'
                    | b'<'
                    | b'>'
                    | b'~'
                    | b'/'
            ) {
                let Some(&nb) = bytes.get(i + 1) else {
                    break;
                };
                if nb >= 0x80 {
                    return cite_key_unicode(rest);
                }
                if nb.is_ascii_alphanumeric()
                    || nb == b'_'
                    || (nb == b'/' && matches!(b, b':' | b'/'))
                {
                    len = i + 1;
                    i += 1;
                } else {
                    break;
                }
            } else {
                break;
            }
        }
        return Some((rest.get(..len)?.into_text(), len + 1));
    }
    cite_key_unicode(rest)
}

#[cold]
fn cite_key_unicode(rest: &str) -> Option<(Text, usize)> {
    let mut chars = rest.char_indices().peekable();
    let (_, first) = chars.next()?;
    // `*` starts a key too, for the `nocite: '@*'` of all references
    // (oracle: `@*x` is the key `*x`, `@**` the key `*` and a `*`).
    if !(first.is_alphanumeric() || first == '_' || first == '*') {
        return None;
    }
    let mut len = first.len_utf8();
    while let Some((offset, c)) = chars.next() {
        let inner_punct = matches!(
            c,
            ':' | '.' | '#' | '$' | '%' | '&' | '-' | '+' | '?' | '<' | '>' | '~' | '/'
        ) && chars.peek().is_some_and(|&(_, next)| {
            next.is_alphanumeric() || next == '_' || (next == '/' && matches!(c, ':' | '/'))
        });
        if c.is_alphanumeric() || c == '_' || inner_punct {
            len = offset + c.len_utf8();
        } else {
            break;
        }
    }
    Some((rest.get(..len)?.into_text(), len + 1))
}

/// Tells whether `text` has a `[` that no later `]` closes, outside escapes.
fn opens_bracket(text: &str) -> bool {
    let mut depth = 0usize;
    let mut escaped = false;
    for c in text.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth > 0
}

/// Finds the citation key in one part of a bracketed citation.
/// Returns the byte index of `@` (or of `-@`), the key and the byte length from that index to the end of the key.
pub fn find_cite_key(part: &str) -> Option<(usize, Text, usize)> {
    let mut prev: Option<char> = None;
    for (i, c) in part.char_indices() {
        if c == '@' && !is_alnum(prev) {
            let (key, len) = cite_key(part.get(i..)?)?;
            return Some((i, key, len));
        }
        prev = Some(c);
    }
    None
}

impl Inl<'_, '_> {
    pub fn cite_note_num(&mut self) -> i64 {
        if !self.p.in_note {
            self.p.note_number += 1;
        }
        self.p.note_number
    }

    pub fn citations(&mut self, parts: &[&str]) -> Option<Vec<Citation>> {
        // Fast path for a single citation part (the common case, e.g. `[@key]`).
        if let [part] = parts {
            let at = find_cite_key(part)?;
            let (raw_prefix, rest) = part.split_at(at.0);
            if opens_bracket(raw_prefix) {
                return None;
            }
            let saved_note_number = self.p.note_number;
            let note_num = self.cite_note_num();
            let failures = self.p.emphasis_failures;
            let (prefix_str, mode) = match raw_prefix.strip_suffix('-') {
                Some(stripped) => (stripped, CitationMode::SuppressAuthor),
                None => (raw_prefix, CitationMode::NormalCitation),
            };
            let suffix_text = rest.get(at.2..).unwrap_or("");
            let prefix_trimmed = prefix_str.trim_start_matches(SPACE);
            let prefix = if prefix_trimmed.is_empty() {
                Vec::new()
            } else {
                trim_inlines(self.sub(prefix_trimmed, false))
            };
            let suffix = self.suffix(suffix_text);
            for text in [prefix_str, suffix_text] {
                if text.contains(['*', '_']) {
                    let number = self.p.note_number;
                    let _ = self.sub(&weavon_ast::join_text!(text, "]"), false);
                    self.p.note_number = number;
                }
            }
            if self.p.emphasis_failures != failures {
                self.p.note_number = saved_note_number;
                return None;
            }
            let final_note_num = if !self.p.in_note {
                self.p.note_number
            } else {
                note_num
            };
            return Some(vec![Citation {
                id: at.1,
                prefix,
                suffix,
                mode,
                note_num: final_note_num,
                hash: 0,
            }]);
        }
        let keys = parts
            .iter()
            .map(|part| find_cite_key(part))
            .collect::<Option<Vec<_>>>()?;
        // Oracle: in `[[@a]]` the key is in an inner bracket, so the
        // outer bracket is no citation.
        if parts
            .iter()
            .zip(&keys)
            .any(|(part, at)| opens_bracket(part.get(..at.0).unwrap_or("")))
        {
            return None;
        }
        let saved_note_number = self.p.note_number;
        let note_num = self.cite_note_num();
        let failures = self.p.emphasis_failures;
        let mut cites = Vec::with_capacity(parts.len());
        for (part, at) in parts.iter().zip(keys) {
            let (raw_prefix, rest) = part.split_at(at.0);
            let (prefix_str, mode) = match raw_prefix.strip_suffix('-') {
                Some(stripped) => (stripped, CitationMode::SuppressAuthor),
                None => (raw_prefix, CitationMode::NormalCitation),
            };
            let key = at.1;
            let suffix_text = rest.get(at.2..).unwrap_or("");
            let prefix_trimmed = prefix_str.trim_start_matches(SPACE);
            let prefix = if prefix_trimmed.is_empty() {
                Vec::new()
            } else {
                trim_inlines(self.sub(prefix_trimmed, false))
            };
            let suffix = self.suffix(suffix_text);
            // Pandoc parses the bracket content as one text, so an emphasis
            // opener that finds no closer takes the closing bracket.
            for text in [prefix_str, suffix_text] {
                if text.contains(['*', '_']) {
                    let number = self.p.note_number;
                    let _ = self.sub(&weavon_ast::join_text!(text, "]"), false);
                    self.p.note_number = number;
                }
            }
            cites.push(Citation {
                id: key,
                prefix,
                suffix,
                mode,
                note_num,
                hash: 0,
            });
        }
        // An emphasis with no closer in a prefix or a suffix would take
        // the closing bracket, so the text is not a citation.
        if self.p.emphasis_failures != failures {
            self.p.note_number = saved_note_number;
            return None;
        }
        // Oracle: the group takes the note number after the citations in
        // its text (`[@a, also @b]` gives 2 to both).
        if !self.p.in_note {
            for cite in &mut cites {
                cite.note_num = self.p.note_number;
            }
        }
        Some(cites)
    }

    pub fn suffix(&mut self, text: &str) -> Vec<Inline> {
        let t = text.trim_end_matches(SPACE);
        if t.is_empty() {
            return Vec::new();
        }
        let mut out = self.sub(t, false);
        if t.starts_with([' ', '\n']) && !matches!(out.first(), Some(Inline::Space)) {
            out.insert_at(0, Inline::Space);
        }
        out
    }
}
