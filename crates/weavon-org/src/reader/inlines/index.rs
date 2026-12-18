use std::cell::Cell;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::MathType;

const PATTERNS: [&str; 11] = [
    ">>", ">", "@@", "\\)", "\\]", "$$", "$", "]", "[", "\n", "}",
];

fn lookup_pos(entries: &[(usize, usize)], pos: usize) -> Option<usize> {
    entries
        .binary_search_by_key(&pos, |&(k, _)| k)
        .ok()
        .map(|i| entries[i].1)
}

pub(super) struct Index {
    markup: Vec<(usize, usize)>,
    quotes: Vec<(usize, usize)>,
    citations: Vec<(usize, usize)>,
    groups: Vec<(usize, usize)>,
    macros: Vec<(usize, usize)>,
    matches: [Vec<usize>; PATTERNS.len()],
    math_close: Vec<(usize, usize)>,
    environment_ends: Vec<(String, Vec<usize>)>,
    offsets: [Cell<usize>; PATTERNS.len()],
    word: Cell<(usize, usize)>,
}

impl Index {
    pub(super) fn new(text: &str, following: Option<char>) -> Self {
        let mut result = Self {
            markup: Vec::new(),
            quotes: Vec::new(),
            citations: Vec::new(),
            groups: Vec::new(),
            macros: Vec::new(),
            matches: std::array::from_fn(|_| Vec::new()),
            math_close: Vec::new(),
            environment_ends: Vec::new(),
            offsets: std::array::from_fn(|_| Cell::new(0)),
            word: Cell::new((0, 0)),
        };
        let mut closing = [(); 6].map(|()| Vec::new());
        let mut quote_end = [None; 2];
        let mut math_end = None;
        let mut next = following;
        let mut stacks = [Vec::new(), Vec::new(), Vec::new()];
        let mut macros = Vec::new();
        let mut line = 0usize;
        let mut citation_at = None;
        let mut invalid_at = None;
        let mut separator = text.len();
        let mut chars = text.char_indices().rev().peekable();
        while let Some((pos, c)) = chars.next() {
            let before = chars.peek().map(|(_, c)| *c);
            let tail = weavon_core::shared::str_from(text, pos);
            if c == '\n' {
                line += 1;
            }
            if let Some(k) = "*/_+=~".find(c) {
                let code = matches!(c, '=' | '~');
                if next.is_some_and(|c: char| !c.is_whitespace() && (code || c != '\\'))
                    && let Some(&(end, close_line)) = closing.at(k).last()
                    && end > pos + 1
                    && line - close_line <= 1
                {
                    result.markup.push((pos, end));
                    if !code && before.is_none_or(pre_char) {
                        closing[k].pop();
                    }
                }
                if next.is_none_or(post_char)
                    && before.is_some_and(|c: char| {
                        !c.is_whitespace() && (code || !matches!(c, '^' | '_'))
                    })
                {
                    closing.at_mut(k).push((pos, line));
                }
            }
            if let Some(k) = "'\"".find(c) {
                if next.is_some_and(|c: char| !c.is_whitespace())
                    && let Some(end) = quote_end.copy_at(k)
                    && end > pos + 1
                {
                    result.quotes.push((pos, end));
                }
                if before.is_some_and(|c| !c.is_whitespace())
                    && (c == '"' || next.is_none_or(post_char))
                {
                    *quote_end.at_mut(k) = Some(pos);
                }
            }
            if c == '$' {
                if let Some(end) = math_end {
                    result.math_close.push((pos, end));
                }
                if before.is_some_and(|c| !c.is_whitespace())
                    && next.is_none_or(|c| c.is_whitespace() || ",.;:?-\'\")".contains(c))
                {
                    math_end = Some(pos);
                }
            }
            // Each citation part uses only its first at sign.
            if c == '@' {
                citation_at = Some((pos, next.is_some_and(citation_key_char)));
            }
            if c == ';' {
                if let Some((at, false)) = citation_at.filter(|(at, _)| *at < separator) {
                    invalid_at = Some(at);
                }
                separator = pos;
            }
            if before != Some('\\') {
                if let Some(k) = "]})".find(c) {
                    stacks.at_mut(k).push(pos);
                }
                if let Some(k) = "[{(".find(c)
                    && let Some(end) = stacks[k].pop()
                {
                    result.groups.push((pos, end));
                    if (tail.starts_with("[cite:") || tail.starts_with("[cite/"))
                        && let Some((at, true)) = citation_at
                        && at < end
                        && invalid_at.is_none_or(|bad| bad >= end)
                    {
                        result.citations.push((pos, end));
                    }
                }
            }
            if c == '}' && tail.starts_with("}}}") && before != Some('}') {
                let run = tail.bytes().take_while(|&b| b == b'}').count();
                for offset in (0..run / 3).rev() {
                    macros.push(pos + offset * 3);
                }
            }
            if c == '{'
                && tail.starts_with("{{{")
                && before != Some('{')
                && let Some(end) = macros.pop()
            {
                result.macros.push((pos, end));
            }
            if let Some(name) = tail
                .strip_prefix("\\end{")
                .and_then(crate::reader::blocks::latex_name)
            {
                let end_pos = pos + 6 + name.len();
                if let Some((_, list)) = result.environment_ends.iter_mut().find(|(k, _)| k == name)
                {
                    list.push(end_pos);
                } else {
                    result
                        .environment_ends
                        .push((name.to_owned(), vec![end_pos]));
                }
            }
            for (pattern, matches) in PATTERNS.iter().zip(&mut result.matches) {
                if tail.starts_with(pattern) {
                    matches.push(pos);
                }
            }
            next = Some(c);
        }
        result.markup.reverse();
        result.quotes.reverse();
        result.citations.reverse();
        result.groups.reverse();
        result.macros.reverse();
        result.math_close.reverse();
        for (positions, offset) in result.matches.iter().zip(&result.offsets) {
            offset.set(positions.len());
        }
        result
    }

    pub(super) fn find(&self, start: usize, pattern: &str) -> Option<usize> {
        let id = PATTERNS.iter().position(|p| *p == pattern)?;
        let positions = &self.matches[id];
        let mut cursor = self.offsets[id].get();
        while cursor > 0 && positions.copy_at(cursor - 1) < start {
            cursor -= 1;
        }
        self.offsets[id].set(cursor);
        positions.get(cursor.checked_sub(1)?).copied()
    }

    pub(super) fn link<'a>(
        &self,
        text: &'a str,
        start: usize,
    ) -> Option<(usize, &'a str, Option<&'a str>)> {
        let destination_end = self.next_match(start, "]")?;
        if destination_end == start
            || self
                .next_match(start, "[")
                .is_some_and(|pos| pos < destination_end)
            || self
                .next_match(start, "\n")
                .is_some_and(|pos| pos < destination_end)
        {
            return None;
        }
        let destination = weavon_core::shared::str_range(text, start, destination_end);
        let rest = weavon_core::shared::str_from(text, destination_end + 1);
        if rest.starts_with(']') {
            return Some((destination_end + 2, destination, None));
        }
        if !rest.starts_with('[') {
            return None;
        }
        let start = destination_end + 2;
        let end = self.next_match(start, "]")?;
        (end > start && weavon_core::shared::str_from(text, end).starts_with("]]")).then(|| {
            (
                end + 2,
                destination,
                Some(weavon_core::shared::str_range(text, start, end)),
            )
        })
    }

    pub(super) fn next_match(&self, start: usize, pattern: &str) -> Option<usize> {
        let id = PATTERNS.iter().position(|p| *p == pattern)?;
        let positions = &self.matches[id];
        let offset = positions.partition_point(|&pos| pos >= start);
        positions.get(offset.checked_sub(1)?).copied()
    }

    /// Returns the end of the run of letters, digits, `-` and `_` at `start`.
    /// A start inside the last run gives the same end without a new scan.
    pub(super) fn word_end(&self, text: &str, start: usize) -> usize {
        let (first, end) = self.word.get();
        if first <= start && start <= end && end > first {
            return end;
        }
        let end = start
            + weavon_core::shared::str_from(text, start)
                .find(|c: char| !(c.is_alphanumeric() || "-_".contains(c)))
                .unwrap_or(text.len() - start);
        self.word.set((start, end));
        end
    }

    /// Returns the end of the first `\\end{NAME}` after `pos`.
    pub(super) fn environment_end(&self, name: &str, pos: usize) -> Option<usize> {
        let ends = self
            .environment_ends
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v)?;
        // The positions are in falling order.
        let count = ends.partition_point(|&end| end > pos);
        ends.get(count.checked_sub(1)?).copied()
    }

    pub(super) fn citation(&self, pos: usize) -> Option<usize> {
        lookup_pos(&self.citations, pos)
    }

    pub(super) fn code_end(&self, char: char, pos: usize, can_open: bool) -> Option<usize> {
        (matches!(char, '=' | '~') && can_open)
            .then(|| self.markup(pos))
            .flatten()
    }

    pub(super) fn markup(&self, pos: usize) -> Option<usize> {
        lookup_pos(&self.markup, pos)
    }

    pub(super) fn group(&self, pos: usize) -> Option<usize> {
        lookup_pos(&self.groups, pos)
    }

    pub(super) fn macro_end(&self, pos: usize) -> Option<usize> {
        lookup_pos(&self.macros, pos)
    }

    pub(super) fn quote(&self, pos: usize) -> Option<usize> {
        lookup_pos(&self.quotes, pos)
    }

    pub(super) fn script<'a>(
        &self,
        text: &'a str,
        pos: usize,
        setting: &str,
    ) -> Option<(usize, &'a str)> {
        if setting == "nil" {
            return None;
        }
        let start = pos + 1;
        let tail = text.get(start..)?;
        let first = tail.chars().next()?;
        if first == '{' || (first == '(' && setting == "t") {
            let end = self.group(start)?;
            let body = if first == '{' {
                weavon_core::shared::str_range(text, start + 1, end)
            } else {
                text.at(start..=end)
            };
            return Some((end + 1, body));
        }
        if setting != "t" {
            return None;
        }
        if first == '*' {
            return Some((start + 1, "*"));
        }
        let offset = usize::from(matches!(first, '+' | '-'));
        let signed = weavon_core::shared::str_from(tail, offset);
        let len = signed
            .find(|c: char| !c.is_alphanumeric())
            .unwrap_or(signed.len());
        (len > 0).then(|| {
            (
                start + offset + len,
                weavon_core::shared::str_to(tail, offset + len),
            )
        })
    }

    pub(super) fn math<'a>(&self, text: &'a str, pos: usize) -> Option<(usize, &'a str, MathType)> {
        let tail = text.get(pos..)?;
        if tail.starts_with("$$") {
            let end = self.find(pos + 2, "$$")?;
            return Some((
                end + 2,
                weavon_core::shared::str_range(text, pos + 2, end),
                MathType::DisplayMath,
            ));
        }
        if weavon_core::shared::str_from(tail, 1)
            .starts_with(|c: char| c.is_whitespace() || matches!(c, '.' | ','))
        {
            return None;
        }
        let end = lookup_pos(&self.math_close, pos)?;
        (end > pos + 1).then(|| {
            (
                end + 1,
                weavon_core::shared::str_range(text, pos + 1, end),
                MathType::InlineMath,
            )
        })
    }
}

pub(super) fn pre_char(c: char) -> bool {
    c.is_whitespace() || "(\"'-{\u{200b}".contains(c)
}

fn post_char(c: char) -> bool {
    c.is_whitespace() || "!\"'),-.:;?[}\u{200b}".contains(c)
}

pub(super) fn citation_key_char(c: char) -> bool {
    c.is_alphanumeric() || "_-.:/#$%&+?<>~".contains(c)
}
