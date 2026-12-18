use super::*;
use weavon_core::shared::text_from;

/// The math delimiter kinds: `$`, `$$`, then `(` and `[` with one and with two
/// backslashes.
pub(super) const MATH_KINDS: usize = 6;

/// The result of a search for the end of math content.
#[derive(Clone, Copy)]
pub(super) enum MathEnd {
    /// The content ends at the first index; the closer ends at the second.
    Found(usize, usize),
    /// No content here, and no content that starts before the index.
    FailedUntil(usize),
    /// No content here.
    Rejected,
}

/// The environments that `raw_tex` reads. Found with the oracle.
pub(super) const MATH_ENVIRONMENTS: &[&str] = &[
    "align",
    "align*",
    "alignat",
    "alignat*",
    "darray",
    "darray*",
    "dgroup",
    "dgroup*",
    "displaymath",
    "dmath",
    "dmath*",
    "eqnarray",
    "eqnarray*",
    "equation",
    "equation*",
    "flalign",
    "flalign*",
    "gather",
    "gather*",
    "math",
    "multline",
    "multline*",
    "subequations",
];

/// Removes the white space at both ends of math content. A space that a
/// backslash escapes stays.
fn trim_math(body: &str) -> Text {
    let body = body.trim_start();
    let mut end = body.len();
    while let Some(c) = body.at(..end).chars().next_back() {
        let before = body.at(..end - c.len_utf8()).chars().next_back();
        if !c.is_whitespace() || before == Some('\\') {
            break;
        }
        end -= c.len_utf8();
    }
    text_from(body.at(..end))
}

impl Special {
    /// `$x$` and `$$x$$`.
    pub(super) fn dollar_math(&mut self, chars: &[char], index: usize) -> Option<(Inline, usize)> {
        if chars.get(index + 1) == Some(&'$') {
            let (body, next) = self.math_content(chars, index + 2, &['$', '$'], 1)?;
            return Some((Inline::Math(MathType::DisplayMath, trim_math(&body)), next));
        }
        let first = *chars.get(index + 1)?;
        if is_haskell_space(first) || first == '$' {
            return None;
        }
        let (body, next) = self.math_content(chars, index + 1, &['$'], 0)?;
        Some((Inline::Math(MathType::InlineMath, body), next))
    }

    /// `\(x\)` and `\[x\]`, with `slashes` backslashes before each bracket.
    pub(super) fn backslash_math(
        &mut self,
        chars: &[char],
        index: usize,
        slashes: usize,
    ) -> Option<(Inline, usize)> {
        if !(0..slashes).all(|offset| chars.get(index + offset) == Some(&'\\')) {
            return None;
        }
        let (close, kind, slot) = match chars.get(index + slashes)? {
            '(' => (')', MathType::InlineMath, 2),
            '[' => (']', MathType::DisplayMath, 3),
            _ => return None,
        };
        let mut closer = vec!['\\'; slashes];
        closer.push(close);
        let slot = slot + 2 * (slashes - 1);
        let (body, next) = self.math_content(chars, index + slashes + 1, &closer, slot)?;
        Some((Inline::Math(kind, trim_math(&body)), next))
    }

    /// Returns the math content from `start` to `closer`, and the index after
    /// the closer. `kind` is the delimiter kind. The content has at least one
    /// character, no blank line and no carriage return. A backslash escapes
    /// the next character, also a carriage return. A balanced brace group is
    /// one unit, in which a closer and a carriage return are text.
    fn math_content(
        &mut self,
        chars: &[char],
        start: usize,
        closer: &[char],
        kind: usize,
    ) -> Option<(Text, usize)> {
        if self
            .math_failed_until
            .get(kind)
            .is_none_or(|until| start < *until)
        {
            return None;
        }
        match self.find_math_end(chars, start, closer, kind) {
            MathEnd::Found(end, next) => Some((collect(chars, start, end), next)),
            MathEnd::Rejected => None,
            MathEnd::FailedUntil(until) => {
                if let Some(slot) = self.math_failed_until.get_mut(kind) {
                    *slot = until;
                }
                None
            }
        }
    }

    /// Searches the end of math content of the delimiter kind `kind`. The
    /// kind `$` adds its rules: the closer has no unescaped space before it
    /// and no ASCII digit after it.
    fn find_math_end(
        &mut self,
        chars: &[char],
        start: usize,
        closer: &[char],
        kind: usize,
    ) -> MathEnd {
        let inline_dollar = kind == 0;
        let mut at = start;
        let mut escaped = false;
        let mut visited = Vec::new();
        // A start inside a skipped brace group can still find its content, so
        // a failure after the group fails only the states before it.
        let mut states_before_group = None;
        let end = loop {
            // The start has its own rule (a closer there is no content), so
            // only a later state has an end that other searches share.
            if at != start {
                if let Some(end) = self.math_ends.get(&(kind, at, escaped)) {
                    break *end;
                }
                visited.push((at, escaped));
            }
            #[cfg(test)]
            MATH_STEPS.with(|steps| steps.set(steps.get() + 1));
            let Some(&c) = chars.get(at) else {
                break MathEnd::FailedUntil(at);
            };
            if chars.get(at..at + closer.len()) == Some(closer) {
                if at == start {
                    break MathEnd::Rejected;
                }
                if inline_dollar {
                    let space_before = chars.get(at - 1).is_some_and(|c| is_space(*c));
                    let digit_after = chars
                        .get(at + closer.len())
                        .is_some_and(char::is_ascii_digit);
                    if (space_before && !escaped) || digit_after {
                        break MathEnd::Rejected;
                    }
                }
                break MathEnd::Found(at, at + closer.len());
            }
            escaped = false;
            match c {
                '\r' => break MathEnd::FailedUntil(at),
                '\n' => {
                    if starts_blank_line(chars, at) {
                        break MathEnd::FailedUntil(at);
                    }
                    at += 1;
                }
                '{' => match self.math_group_end(chars, at) {
                    Some(end) => {
                        at = end;
                        states_before_group = Some(visited.len());
                    }
                    None => break MathEnd::FailedUntil(at),
                },
                '\\' => {
                    if at + 1 == chars.len() {
                        break MathEnd::FailedUntil(at);
                    }
                    at += 2;
                    escaped = true;
                }
                _ => at += 1,
            }
        };
        let skipped = |index: usize| states_before_group.is_some_and(|before| index < before);
        for (index, (at, escaped)) in visited.into_iter().enumerate() {
            let end = match end {
                MathEnd::FailedUntil(_) if skipped(index) => MathEnd::Rejected,
                end => end,
            };
            self.math_ends.insert((kind, at, escaped), end);
        }
        match end {
            MathEnd::FailedUntil(_) if states_before_group.is_some() => MathEnd::Rejected,
            end => end,
        }
    }
}
