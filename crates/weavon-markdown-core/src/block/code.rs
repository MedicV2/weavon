use super::*;
use weavon_ast::slicing::CellExt as _;
use weavon_core::shared::text_from;

pub fn fence_open(s: &str) -> Option<(char, usize, usize, &str)> {
    let ind = indent(s);
    if ind > 3 {
        return None;
    }
    let t = s.get(ind..)?;
    let c = t.chars().next()?;
    if c != '`' && c != '~' {
        return None;
    }
    let n = t.len() - t.trim_start_matches(c).len();
    if n < 3 {
        return None;
    }
    let info = t.get(n..)?;
    if c == '`' && info.contains('`') {
        return None;
    }
    Some((c, n, ind, info))
}

/// Tells whether the line `t` closes a fence of `n` or more characters `c`.
fn closes_code_fence(t: &str, c: char, n: usize) -> bool {
    if indent(t) >= 4 {
        return false;
    }
    let tt = t.trim_matches(SPACE);
    tt.len() - tt.trim_start_matches(c).len() >= n && tt.trim_start_matches(c).is_empty()
}

impl Parser {
    /// Parses a fenced code block at `lines`, which start at line `at` of
    /// the slice of `fences`.
    pub fn fenced_code(
        &mut self,
        lines: &[Ln],
        at: usize,
        fences: &mut FenceMemo,
        out: &mut Vec<Block>,
    ) -> Option<usize> {
        let first = lines.first()?;
        let (c, n, ind, info) = fence_open(first.t())?;
        let (from, end) = (
            fences.tokens.offset + at,
            fences.tokens.offset + at + lines.len(),
        );
        if fences
            .tokens
            .fences_cover(FenceSearch::Block, c, from, n, end)
        {
            #[cfg(test)]
            crate::check_cache(&false, || {
                lines.iter().skip(1).any(|l| closes_code_fence(l.t(), c, n))
            });
            return None;
        }
        let enabled = if c == '`' {
            self.ext(Extension::BacktickCodeBlocks)
        } else {
            self.ext(Extension::FencedCodeBlocks)
        };
        if !enabled {
            return None;
        }
        let info = info.trim_matches(SPACE);
        let mut raw_format = None;
        let attr = if info.is_empty() {
            Attr::default()
        } else if info.starts_with('{') {
            if let Some(format) = self.raw_attribute(info) {
                raw_format = Some(format);
                Attr::default()
            } else if self.ext(Extension::FencedCodeAttributes) {
                self.parse_attr(info)?
            } else {
                return None;
            }
        } else {
            // Oracle probes: `foo{.bar}` is the class `foo` and an attribute
            // block. `foo}` and `f{o` are no fence information.
            let word = info
                .split(|c: char| c.is_whitespace() || c == '{')
                .next()
                .unwrap_or("");
            if word.contains('}') {
                return None;
            }
            let after = info.get(word.len()..).unwrap_or("").trim_matches(SPACE);
            let mut attr = if after.is_empty() {
                Attr::default()
            } else if after.starts_with('{') && self.ext(Extension::FencedCodeAttributes) {
                self.parse_attr(after)?
            } else {
                return None;
            };
            attr.classes.insert(0, language_id(word));
            attr
        };
        let mut j = 1;
        let mut closed = false;
        let mut total_len = 0usize;
        while let Some(line) = lines.get(j) {
            crate::step(1);
            let t = line.t();
            if closes_code_fence(t, c, n) {
                closed = true;
                j += 1;
                break;
            }
            if j > 1 {
                total_len += 1;
            }
            total_len += t.len();
            j += 1;
        }
        if !closed {
            let mut failures = fences.tokens.ensure_fences().write_ref();
            failures.record(FenceSearch::Block, c, from, n, end);
            return None;
        }
        let body_end = j - 1;
        let body_lines = lines.get(1..body_end).unwrap_or(&[]);
        let text = if ind == 0
            && !body_lines.is_empty()
            && body_lines.iter().all(|l| l.raw.is_none())
            && let Some((src, start, end)) = contiguous_lines_span(body_lines)
        {
            text_from(src.get(start..end).unwrap_or(""))
        } else {
            let mut text = Text::with_capacity(total_len);
            for (idx, line) in body_lines.iter().enumerate() {
                if idx > 0 {
                    text.push('\n');
                }
                text.push_str(&line.code_text(ind, self.tab_stop, false));
            }
            text
        };
        match raw_format {
            Some(format) => {
                if format.as_str() == "tex" {
                    self.phase2_extra += 1;
                }
                out.push(Block::raw_block(self.raw_format(&format, &text), text));
            }
            None => out.push(Block::code_block(attr, text)),
        }
        Some(j)
    }

    fn raw_attribute(&self, info: &str) -> Option<Text> {
        if !self.ext(Extension::RawAttribute) {
            return None;
        }
        let inner = info
            .strip_prefix('{')?
            .strip_suffix('}')?
            .trim_matches(SPACE);
        let name = inner.strip_prefix('=')?;
        (!name.is_empty()
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-'))
        .then(|| text_from(name))
    }

    pub fn indented_code(&mut self, lines: &[Ln], out: &mut Vec<Block>) -> usize {
        let mut body: Vec<Cow<'_, str>> = Vec::new();
        let mut j = 0;
        let mut last_text = 0;
        while let Some(line) = lines.get(j) {
            crate::step(1);
            if line.is_blank() {
                body.push(line.code_text(4, self.tab_stop, true));
                j += 1;
                continue;
            }
            if line.indent() < 4 {
                break;
            }
            body.push(line.code_text(4, self.tab_stop, true));
            j += 1;
            last_text = j;
        }
        body.truncate(last_text);
        let attr = Attr::new("", self.indented_code_classes.clone(), vec![]);
        let mut text = Text::default();
        for (idx, line) in body.iter().enumerate() {
            if idx > 0 {
                text.push('\n');
            }
            text.push_str(line);
        }
        out.push(Block::code_block(attr, text));
        last_text
    }
}

pub fn language_id(word: &str) -> Text {
    if word
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return text_from(word);
    }
    let lower: Text = if word.is_ascii() {
        text_from(word).to_ascii_lowercase()
    } else {
        word.chars().flat_map(char::to_lowercase).collect()
    };
    match lower.as_str() {
        "c++" => Text::new("cpp"),
        "objective-c" => Text::new("objectivec"),
        _ => lower,
    }
}
