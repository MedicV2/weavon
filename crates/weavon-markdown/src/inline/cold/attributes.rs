use super::*;
use weavon_core::shared::{IntoText, text_from};

pub(crate) fn parse_attributes(s: &str, escapable: impl Fn(u8) -> bool) -> Option<(Attr, usize)> {
    let body = s.strip_prefix('{')?;
    let mut attr = Attr::default();
    let mut k = 0;
    let bytes = body.as_bytes();
    loop {
        while bytes.get(k).is_some_and(|b| b.is_ascii_whitespace()) {
            k += 1;
        }
        match bytes.get(k)? {
            b'}' => return Some((attr, k + 2)),
            b'#' => {
                let start = k + 1;
                k = start;
                while bytes.get(k).is_some_and(|b| is_ident_byte(*b)) {
                    k += 1;
                }
                if k == start {
                    return None;
                }
                attr.id = text_from(body.get(start..k)?);
            }
            b'.' => {
                let start = k + 1;
                k = start;
                while bytes.get(k).is_some_and(|b| is_ident_byte(*b)) {
                    k += 1;
                }
                if k == start {
                    return None;
                }
                attr.classes.push(text_from(body.get(start..k)?));
            }
            b'-' if bytes
                .get(k + 1)
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'}') =>
            {
                attr.classes.push("unnumbered".into_text());
                k += 1;
            }
            _ => {
                let start = k;
                while bytes
                    .get(k)
                    .is_some_and(|b| is_ident_byte(*b) || *b == b':')
                {
                    k += 1;
                }
                if k == start || bytes.get(k) != Some(&b'=') {
                    return None;
                }
                let key = text_from(body.get(start..k)?);
                k += 1;

                let value = match bytes.get(k) {
                    Some(&q) if q == b'"' || q == b'\'' => {
                        let vstart = k + 1;
                        k = vstart;
                        let mut v = Text::default();
                        loop {
                            match bytes.get(k)? {
                                b'\\' if bytes.get(k + 1).is_some_and(|b| escapable(*b)) => {
                                    let ch = body.get(k + 1..)?.chars().next()?;
                                    v.push(ch);
                                    k += 1 + ch.len_utf8();
                                }
                                b if *b == q => break,
                                _ => {
                                    let ch = body.get(k..)?.chars().next()?;
                                    v.push(ch);
                                    k += ch.len_utf8();
                                }
                            }
                        }
                        k += 1;
                        // A quoted value decodes character references; an
                        // unquoted value keeps them as text.
                        decode_entities(&v)
                    }
                    _ => {
                        let mut v = Text::default();
                        while let Some(&b) = bytes.get(k) {
                            if b.is_ascii_whitespace() || b == b'}' {
                                break;
                            }
                            let escaped =
                                b == b'\\' && bytes.get(k + 1).is_some_and(|b| escapable(*b));
                            if escaped {
                                k += 1;
                            }
                            let ch = body.get(k..)?.chars().next()?;
                            v.push(ch);
                            k += ch.len_utf8();
                        }
                        v
                    }
                };
                match key.as_str() {
                    "id" => attr.id = value,
                    "class" => attr.classes.extend(value.split_whitespace().map(Text::new)),
                    _ => attr.attributes.push((key, value)),
                }
            }
        }
    }
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b':' || b == b'.' || b >= 0x80
}

impl<'a, 's> ColdInl<'_, 'a, 's> {
    pub(crate) fn attrs_at(&mut self, from: usize) -> Option<(Attr, usize)> {
        if self.s.byte(from) != Some(b'{') {
            return None;
        }
        let ident =
            |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.') || !c.is_ascii();
        let mut attr = Attr::default();
        let mut k = from + 1;
        loop {
            while let Some(ch) = self.s.char_at(k) {
                if !ch.is_whitespace() {
                    break;
                }
                k += ch.len_utf8();
            }
            let c = self.s.char_at(k)?;
            match c {
                '}' => return Some((attr, k + 1)),
                '=' if k == from + 1 => return None,
                '#' | '.' => {
                    let start = k + 1;
                    k = start;
                    while let Some(ch) = self.s.char_at(k) {
                        if !ident(ch) {
                            break;
                        }
                        k += ch.len_utf8();
                    }
                    if k == start {
                        return None;
                    }
                    let name = self.text(start, k);
                    if c == '#' {
                        attr.id = name;
                    } else {
                        attr.classes.push(name);
                    }
                }
                '-' if self
                    .s
                    .char_at(k + 1)
                    .is_some_and(|ch| ch.is_whitespace() || ch == '}') =>
                {
                    attr.classes.push("unnumbered".into_text());
                    k += 1;
                }
                _ => {
                    let start = k;
                    while let Some(ch) = self.s.char_at(k) {
                        if !(ident(ch) || ch == ':') {
                            break;
                        }
                        k += ch.len_utf8();
                    }
                    if k == start || self.s.byte(k) != Some(b'=') {
                        return None;
                    }
                    let key = self.text(start, k);
                    k += 1;
                    let value = match self.s.byte(k) {
                        Some(qb @ (b'"' | b'\'')) => {
                            let q = char::from(qb);
                            // A backslash escapes only a character of the
                            // escape set of the flavor; a quoted value then
                            // decodes character references.
                            let kind = if self.escapable(q) {
                                Find::Unescaped(q)
                            } else {
                                Find::Char(q)
                            };
                            let end = self.find(kind, k + 1)?;
                            let mut v = Text::default();
                            let mut visible = false;
                            let mut j = k + 1;
                            while j < end {
                                let ch = self.s.char_at(j)?;
                                let next_j = j + ch.len_utf8();
                                if ch == '\n' {
                                    // A line break is a space, but not
                                    // before the first visible character.
                                    if !visible {
                                        return None;
                                    }
                                    v.push(' ');
                                    j = next_j;
                                    continue;
                                }
                                visible |= !SPACE.contains(&ch);
                                if ch == '\\'
                                    && next_j < end
                                    && let Some(n) = self.s.char_at(next_j)
                                    && self.escapable(n)
                                {
                                    v.push(n);
                                    j = next_j + n.len_utf8();
                                } else {
                                    v.push(ch);
                                    j = next_j;
                                }
                            }
                            k = end + 1;
                            decode_entities(&v)
                        }
                        _ => {
                            let mut v = Text::default();
                            while let Some(ch) = self.s.char_at(k) {
                                if ch.is_whitespace() || ch == '}' {
                                    break;
                                }
                                let next_k = k + ch.len_utf8();
                                if ch == '\\'
                                    && let Some(n) = self.s.char_at(next_k)
                                    && n.is_ascii_punctuation()
                                    && self.escapable(n)
                                {
                                    v.push(n);
                                    k = next_k + n.len_utf8();
                                } else {
                                    v.push(ch);
                                    k = next_k;
                                }
                            }
                            v
                        }
                    };
                    match key.as_str() {
                        "id" => attr.id = value,
                        "class" => attr.classes.extend(value.split_whitespace().map(Text::new)),
                        _ => attr.attributes.push((key, value)),
                    }
                }
            }
        }
    }
}
