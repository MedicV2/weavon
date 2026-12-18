use super::*;
use weavon_core::shared::text_from;

/// Returns the length of the MultiMarkdown attribute key at the start of
/// `s` when an `=` follows it: a letter, then letters, digits and `-_:.`.
pub(super) fn mmd_key(s: &str) -> Option<usize> {
    if !s.starts_with(|c: char| c.is_alphabetic()) {
        return None;
    }
    let len = s
        .find(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')))
        .unwrap_or(s.len());
    s.get(len..)?.starts_with('=').then_some(len)
}

/// Returns the start of the first `key=value` word of a reference
/// definition line `t` that does not start the line. A title that ends
/// before white space or the end of the line is skipped.
pub(super) fn mmd_pairs_start(t: &str) -> Option<usize> {
    let mut skip_to = 0;
    for (i, c) in t.char_indices() {
        if i == 0 || i < skip_to || !t.get(..i).is_some_and(|b| b.ends_with(SPACE)) {
            continue;
        }
        let rest = t.get(i..)?;
        if matches!(c, '"' | '\'' | '(')
            && let Some((_, after)) = title_of(rest)
            && (after.is_empty() || after.starts_with(SPACE))
        {
            skip_to = t.len() - after.len();
        } else if mmd_key(rest).is_some() {
            return Some(i);
        }
    }
    None
}

/// Parses MultiMarkdown `key=value` pairs from `first` and from the lines
/// of `next` that continue them. Pairs are separated by white space, and a
/// quoted value can span lines. Returns the pairs and the number of lines
/// of `next` that they use, or `None` when other text follows them.
pub(super) fn mmd_pairs(first: &str, next: &[Ln]) -> Option<(Vec<(Text, Text)>, usize)> {
    let mut pairs = Vec::new();
    let mut line = first;
    let mut used = 0;
    let mut pos = 0;
    loop {
        crate::step(1);
        pos = line.len() - line.get(pos..)?.trim_start_matches(SPACE).len();
        if pos == line.len() {
            match next.get(used) {
                Some(l) if !l.is_blank() && mmd_key(l.t().trim_start_matches(SPACE)).is_some() => {
                    line = l.t();
                    pos = 0;
                    used += 1;
                    continue;
                }
                _ => return Some((pairs, used)),
            }
        }
        let rest = line.get(pos..)?;
        let key_len = mmd_key(rest)?;
        let key = rest.get(..key_len)?;
        pos += key_len + 1;
        let rest = line.get(pos..)?;
        let value = match rest.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let mut value = Text::default();
                let mut part = rest.get(1..)?;
                loop {
                    crate::step(part.len());
                    if let Some(end) = part.find(quote) {
                        value.push_str(part.get(..end)?);
                        pos = line.len() - part.len() + end + 1;
                        break;
                    }
                    value.push_str(part);
                    value.push(' ');
                    let l = next.get(used).filter(|l| !l.is_blank())?;
                    line = l.t();
                    part = line;
                    used += 1;
                }
                if !line.get(pos..)?.is_empty() && !line.get(pos..)?.starts_with(SPACE) {
                    return None;
                }
                value
            }
            _ => {
                let len = rest.find(SPACE).unwrap_or(rest.len());
                pos += len;
                text_from(rest.get(..len)?)
            }
        };
        pairs.push((text_from(key), value));
    }
}

/// Makes the attributes of MultiMarkdown pairs: `id` is the identifier and
/// each `class` value adds its words as classes.
pub(super) fn mmd_attr(pairs: Vec<(Text, Text)>) -> Attr {
    let mut attr = Attr::default();
    for (key, value) in pairs {
        match key.as_str() {
            "id" => attr.id = value,
            "class" => attr
                .classes
                .extend(value.split(SPACE).filter(|w| !w.is_empty()).map(Text::from)),
            _ => attr.attributes.push((key, value)),
        }
    }
    attr
}

/// Returns the text before a MultiMarkdown heading label and the label: the
/// bracket group that ends `s`, with nested brackets and escapes (oracle
/// probes: `E [[b]]` gives `[b]`, `E [b\]]` gives `b\]`).
pub fn mmd_label(s: &str) -> Option<(&str, &str)> {
    let body = s.trim_end_matches(SPACE).strip_suffix(']')?;
    let mut opens = Vec::new();
    let mut escaped = false;
    for (i, b) in body.bytes().enumerate() {
        crate::step(1);
        if escaped {
            escaped = false;
            continue;
        }
        match b {
            b'\\' => escaped = true,
            b'[' => opens.push(i),
            b']' => {
                opens.pop();
            }
            _ => {}
        }
    }
    let open = *opens.last().filter(|_| !escaped)?;
    Some((body.get(..open)?, body.get(open + 1..)?))
}
