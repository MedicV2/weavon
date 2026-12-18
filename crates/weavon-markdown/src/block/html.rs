use super::*;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

mod closer_scan;

pub(super) use closer_scan::{CloserScan, HtmlCloser, HtmlOpener};

/// Returns 0 when `text` has a comment with no end outside code spans, and
/// 1 for a processing instruction with no end.
fn open_comment_or_pi(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut no_closer: HashSet<usize> = HashSet::new();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        crate::step(1);
        match b {
            b'\\' => i += 2,
            b'`' => {
                let n = bytes.get(i..)?.iter().take_while(|c| **c == b'`').count();
                i += n;
                if no_closer.contains(&n) {
                    continue;
                }
                match backtick_run(bytes, i, n) {
                    Some(end) => i = end,
                    None => {
                        no_closer.insert(n);
                    }
                }
            }
            b'<' => {
                let rest = text.get(i..)?;
                if !starts_comment_or_pi(rest) {
                    i += 1;
                    continue;
                }
                match html_comment_or_pi_len(rest) {
                    Some(len) => i += len,
                    None => return Some(usize::from(rest.starts_with("<?"))),
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// Returns the end of the next run of exactly `n` backticks at or after `from`.
fn backtick_run(bytes: &[u8], from: usize, n: usize) -> Option<usize> {
    let mut i = from;
    while let Some(&b) = bytes.get(i) {
        if b != b'`' {
            i += 1;
            continue;
        }
        let m = bytes.get(i..)?.iter().take_while(|c| **c == b'`').count();
        crate::step(1);
        i += m;
        if m == n {
            return Some(i);
        }
    }
    None
}

/// Tells whether `s` starts with a complete tag that ends a paragraph.
pub(crate) fn is_block_tag(s: &str) -> bool {
    is_block_tag_name(s) && html_tag_len(s).is_some()
}

/// Tells whether `s` starts with a block tag that ends a paragraph after
/// text on the same line.
pub(crate) fn is_mid_line_block_tag(s: &str) -> bool {
    is_mid_line_block_tag_name(s) && html_tag_len(s).is_some()
}

/// Maps the position of each `[` in `bytes` that has a matching `]` to the
/// position of that `]`. A `[` or `]` after a backslash does not count.
fn matching_brackets(bytes: &[u8]) -> HashMap<usize, usize> {
    let mut open = Vec::new();
    let mut pairs = HashMap::new();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'\\' => i += 1,
            b'[' => open.push(i),
            b']' => {
                if let Some(start) = open.pop() {
                    pairs.insert(start, i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    pairs
}

/// Returns the byte length of a complete HTML tag at the start of `s`.
pub(crate) fn html_tag_len(s: &str) -> Option<usize> {
    if let Some(len) = html_comment_or_pi_len(s) {
        return Some(len);
    }
    html_tag_name(s)?;
    let mut rest = s.trim_start_matches('<').trim_start_matches('/');
    rest = rest.trim_start_matches(|c: char| c.is_alphanumeric() || matches!(c, '-' | ':' | '_'));
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if rest.starts_with('>') {
            return Some(s.len() - rest.len() + 1);
        }
        if !rest.starts_with(|c: char| c.is_alphabetic() || c == '_') {
            return None;
        }
        rest = rest.trim_start_matches(|c: char| {
            c.is_alphanumeric() || matches!(c, '-' | ':' | '_' | '.')
        });
        let after = rest.trim_start_matches(char::is_whitespace);
        if let Some(value) = after.strip_prefix('=') {
            rest = value.trim_start_matches(char::is_whitespace);
            if let Some(quote @ ('"' | '\'')) = rest.chars().next() {
                rest = rest.get(1..)?;
                rest = rest.get(rest.find(quote)? + 1..)?;
            } else {
                let tail = rest
                    .trim_start_matches(|c: char| !c.is_whitespace() && !matches!(c, '<' | '>'));
                if tail.len() == rest.len() {
                    return None;
                }
                rest = tail;
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// The largest number of open elements of a scan since the last reset.
    pub(crate) static MOST_FRAMES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn closing_tag_end_in(lines: &[Ln], from: Pos, len: usize, limit: usize) -> Option<Pos> {
    let start = from.1 + len + 2;
    let bound = limit.min(lines.len());
    for (k, line) in lines.iter().enumerate().take(bound).skip(from.0) {
        let t = line.t();
        let off = if k == from.0 { start } else { 0 };
        let tail = t.get(off..).unwrap_or("");
        if let Some(gt) = tail.find('>') {
            crate::step(gt + 1);
            return Some((k, off + gt + 1));
        }
        crate::step(tail.len().max(1));
    }
    None
}

fn closing_tag_end_cached(
    lines: &[Ln],
    from: Pos,
    len: usize,
    limit: usize,
    no_gt: &mut Option<GtMiss>,
) -> Option<Pos> {
    let start = (from.0, from.1 + len + 2);
    let bound = limit.min(lines.len());
    if let Some(miss) = *no_gt
        && start >= miss.from
        && bound <= miss.line_bound
    {
        return None;
    }
    let found = closing_tag_end_in(lines, from, len, bound);
    if found.is_none() {
        *no_gt = Some(GtMiss {
            from: start,
            line_bound: bound,
        });
    }
    found
}

#[derive(Clone, Copy)]
struct GtMiss {
    from: Pos,
    line_bound: usize,
}

/// Returns the end position of a raw TeX block (a non-math `\begin{...}`
/// environment or a block-class command) starting at `from` within
/// `lines[..scope]`.
fn raw_tex_block_end(
    lines: &[Ln],
    from: Pos,
    scope: usize,
    at_block_lead: bool,
    raw_ends: &mut RawEnds,
) -> Option<Pos> {
    use weavon_latex_reader::CommandClass;
    let t = lines.get(from.0)?.t();
    let rest = t.get(from.1..)?;
    if let Some(after_begin) = rest.strip_prefix("\\begin{") {
        let name: Text = after_begin.chars().take_while(|c| *c != '}').collect();
        if name.is_empty()
            || !after_begin
                .get(name.len()..)
                .is_some_and(|r| r.starts_with('}'))
            || MATH_ENVIRONMENTS.contains(&name.trim_end_matches('*'))
        {
            return None;
        }
        return raw_ends.tex_env_end(lines, scope, from, &name);
    }
    let name_len = rest
        .get(1..)?
        .find(|c: char| !c.is_alphabetic())
        .unwrap_or(rest.len().saturating_sub(1));
    if name_len == 0 {
        return None;
    }
    let name = rest.get(1..1 + name_len)?;
    let class = weavon_latex_reader::command_class(name);
    if class == CommandClass::Inline || (!at_block_lead && class != CommandClass::Block) {
        return None;
    }
    let bound = scope.min(lines.len());
    let after = lines.get(from.0 + 1..bound).unwrap_or(&[]);
    let (rel_line, col, _) = super::cold_blocks::raw_tex_commands(rest, after, raw_ends)?;
    let end_byte = if rel_line == 0 { from.1 + col } else { col };
    Some((from.0 + rel_line, end_byte))
}

/// Returns the end of a CDATA section whose text starts at `from`: the
/// position after the first `]]>`, or `None` without one. A closing tag of
/// the element `enclosing` at the start of a line ends the paragraph of a
/// complete section, so the section ends before that line (oracle:
/// `<div>`, `<![CDATA[ x`, `</div>`, `]]>` closes the div at line 3). A
/// blank line ends the paragraph, so a section does not continue past it.
fn cdata_end(lines: &[Ln], from: Pos, enclosing: &str) -> std::result::Result<Pos, usize> {
    let mut at = from;
    let mut cut = None;
    loop {
        let Some(line) = lines.get(at.0) else {
            return Err(lines.len());
        };
        if at.0 > from.0 && line.is_blank() {
            return Err(at.0);
        }
        let t = line.t();
        if at.0 > from.0 && cut.is_none() && matches!(tag_of(enclosing, t), Some(Tag::Close)) {
            cut = Some(at);
        }
        let t = t.get(at.1..).unwrap_or("");
        crate::step(t.len().max(1));
        if let Some(k) = t.find("]]>") {
            return Ok(cut.unwrap_or((at.0, at.1 + k + 3)));
        }
        at = (at.0 + 1, 0);
    }
}

/// Tells whether `s` starts with an opening or a closing tag of the element
/// `name`.
fn tag_of(name: &str, s: &str) -> Option<Tag> {
    let (closing, rest) = match s.strip_prefix("</") {
        Some(rest) => (true, rest),
        None => (false, s.strip_prefix('<')?),
    };
    let found = rest.get(..name.len())?;
    if !found.eq_ignore_ascii_case(name) {
        return None;
    }
    let next = rest.get(name.len()..).and_then(|r| r.chars().next());
    if closing {
        // The name of a closing tag ends at its end, as in `</div >`.
        return matches!(next, None | Some(' ' | '>' | '\t' | '\n')).then_some(Tag::Close);
    }
    matches!(next, None | Some(' ' | '>' | '/' | '\t')).then_some(Tag::Open)
}

/// Returns whether the value of the attribute `markdown` of the start tag
/// `tag` makes the content Markdown, or `None` without the attribute.
pub(super) fn markdown_attribute(tag: &str) -> Option<bool> {
    tag_parts(tag)
        .1
        .into_iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("markdown"))
        .map(|(_, value)| value != "0")
}

/// A tag of the element that a `CloserScan` searches.
#[derive(Clone, Copy)]
enum Tag {
    Open,
    Close,
}

impl ColdRef<'_> {
    /// Tells whether `s` starts with a block tag that ends the inline text
    /// of a bracket: the inline parse of Pandoc stops at it.
    pub(crate) fn ends_inline_text(&self, s: &str) -> bool {
        self.ext(Extension::RawHtml)
            && (self.ext(Extension::MarkdownInHtmlBlocks) || self.ext(Extension::MarkdownAttribute))
            && is_mid_line_block_tag(s)
    }

    /// Returns the byte offset in the paragraph text `text` of the first
    /// block tag after the start that is not in a code span. The inline
    /// parse of Pandoc stops there, so the paragraph ends before the tag.
    pub(super) fn inline_block_tag(&self, text: &str) -> Option<usize> {
        let html = self.ext(Extension::RawHtml)
            && (self.ext(Extension::MarkdownInHtmlBlocks)
                || self.ext(Extension::MarkdownAttribute));
        let tex = self.ext(Extension::RawTex) && text.contains('\\');
        if self.split_budget == 0 || !(html || tex) {
            return None;
        }
        // The answer is a `<` of a block tag or a `\\` of a TeX block after
        // the start, so a text with neither needs no scan.
        let tag_after_start = || {
            text.match_indices('<')
                .any(|(i, _)| i > 0 && is_mid_line_block_tag(text.at(i..)))
        };
        if !tex && !(html && tag_after_start()) {
            return None;
        }
        // The last position of each environment end of the text, and its
        // environments.
        let mut environment_ends = None;
        let mut environments = None;
        let bytes = text.as_bytes();
        let brackets = matching_brackets(bytes);
        let lines: Vec<Ln> = text.split('\n').map(|t| Ln::new(t, 0)).collect();
        let mut offsets = Vec::with_capacity(lines.len());
        let mut offset = 0;
        for line in &lines {
            offsets.push(offset);
            offset += line.t().len() + 1;
        }
        let view = View {
            lines: &lines,
            at: 0,
        };
        let mut tokens = TokenIndex::default();
        let mut i = 0;
        let mut j = 0;
        while let Some(&b) = bytes.get(i) {
            crate::step(1);
            while offsets.get(j + 1).is_some_and(|start| *start <= i) {
                j += 1;
            }
            let here = (j, i - offsets.copy_at(j));
            let absolute = |(line, byte): (usize, usize)| offsets.copy_at(line) + byte;
            if let Some(end) = tokens.end(view, here, self.token_rules(true)) {
                i = absolute(end);
                continue;
            }
            match b {
                b'\\' => {
                    if tex
                        && i > 0
                        && super::cold_blocks::tex_block_at(
                            text,
                            i,
                            &mut environment_ends,
                            &mut environments,
                        )
                    {
                        return Some(i);
                    }
                    // An inline TeX argument can contain a block tag.
                    // The Beamer overlay <article> is one such argument.
                    if tex
                        && html
                        && let Some(raw) = crate::raw_tex::inline_command(text.get(i..)?)
                    {
                        i += raw.len;
                        continue;
                    }
                    i += 2;
                }
                // A bracket that a link destination follows is read at
                // its closing bracket.
                b'[' => i = brackets.get(&i).copied().unwrap_or(i + 1),
                b'<' => {
                    let rest = text.get(i..)?;
                    if html && i > 0 && is_mid_line_block_tag(rest) {
                        return Some(i);
                    }
                    i = tokens.tag_end(view, here).map_or(i + 1, absolute);
                }
                _ => i += 1,
            }
        }
        None
    }
}

impl Cold<'_> {
    /// Returns the index of the line that ends a comment or a processing
    /// instruction that the paragraph lines `range` leave open. `at` is the
    /// index of `lines` in the slice of `fences`.
    pub(super) fn open_raw_end(
        &self,
        lines: &[Ln],
        range: Range<usize>,
        at: usize,
        fences: &mut FenceMemo,
    ) -> Option<usize> {
        if !self.ext(Extension::RawHtml) {
            return None;
        }
        let end = range.end;
        let slice = lines.get(range)?;
        if !slice
            .iter()
            .any(|l| l.has_lt() && (l.t().contains("<!--") || l.t().contains("<?")))
        {
            return None;
        }
        let text: Vec<&str> = slice.iter().map(|l| l.t()).collect();
        let kind = open_comment_or_pi(&text.join("\n"))?;
        let slot = fences.raw_ends.get_mut(kind)?;
        let from = at + end + 1;
        if let Some((start, found)) = *slot
            && from >= start
            && found.is_none_or(|m| m >= from)
        {
            return found.map(|m| m - at);
        }
        let closer = if kind == 0 { "-->" } else { ">" };
        let found = lines
            .get(end + 1..)?
            .iter()
            .position(|l| {
                crate::step(1);
                l.t().contains(closer)
            })
            .map(|k| at + end + 1 + k);
        *slot = Some((from, found));
        found.map(|m| m - at)
    }

    /// Finds the closing tag of the element `name` that opens at the start of
    /// `lines[0]`: the line index and the byte position in its text. One
    /// pass finds the closer of each element in it that opens at the start
    /// of a line, so a nested element does not search again.
    pub(super) fn html_closer(
        &mut self,
        scan: CloserScan<'_>,
        lines: &[Ln],
    ) -> Option<(usize, usize)> {
        let first = lines.first()?;
        let name = scan.name;
        let key = |line: &Ln| (line.src_id(), line.text_start(), text_from(name));
        let cached = self
            .cold_state()
            .html_close
            .get(&key(first))
            .and_then(|(found, rest)| match found {
                // No closer up to the end of the slice that the scan read.
                None => (lines.len() <= *rest).then_some(None),
                // The position is in the shared text of the closing line: a line
                // can lose leading spaces after the pass that found its tag.
                Some((distance, src, position)) => {
                    let line = lines.get(*distance).filter(|l| l.src_id() == *src)?;
                    Some(Some((*distance, position.checked_sub(line.off.get())?)))
                }
            });
        let found = match cached {
            Some(found) => found,
            None => {
                let mut results = Vec::new();
                let mut tokens = self.tokens_for(lines);
                let mut raw_ends = std::mem::take(&mut self.cold_state_mut().raw_ends);
                let found = scan.run(
                    self,
                    lines,
                    &mut tokens,
                    &mut raw_ends,
                    |open, close, rest| results.push((open, close, rest)),
                );
                let cs = self.cold_state_mut();
                cs.raw_ends = raw_ends;
                for ((open, open_pos), close, rest) in results {
                    let Some(opener) = lines.get(open) else {
                        continue;
                    };
                    let value = close.and_then(|(j, pos)| {
                        let line = lines.get(j)?;
                        Some((j - open, line.src_id(), line.off.get() + pos))
                    });
                    cs.kept_sources.push(Rc::clone(&opener.src));
                    if let Some((j, _)) = close
                        && let Some(line) = lines.get(j)
                    {
                        cs.kept_sources.push(Rc::clone(&line.src));
                    }
                    let k = (
                        opener.src_id(),
                        opener.off.get() + open_pos,
                        text_from(name),
                    );
                    cs.html_close.insert(k, (value, rest));
                }
                found
            }
        };
        #[cfg(test)]
        crate::check_cache(&found, || {
            scan.run(
                self,
                lines,
                &mut Tokens::default(),
                &mut RawEnds::default(),
                |_, _, _| {},
            )
        });
        found
    }

    /// Finds the end of a comment (`-->`) or a processing instruction (`>`)
    /// that starts in `lines[0]` and does not end there: the line and the
    /// byte position after the end. A search that finds no end marks each
    /// line that it read, so a later token there does not search again.
    pub(super) fn raw_end_below(&mut self, lines: &[Ln], comment: bool) -> Option<(usize, usize)> {
        let last = lines.last()?;
        let end_key = (last.src_id(), last.text_start());
        let key = |line: &Ln| (line.src_id(), line.text_start(), comment);
        let token_end = |t: &str| {
            if comment {
                t.find("-->").map(|i| i + 3)
            } else {
                t.find('>').map(|i| i + 1)
            }
        };
        let mut found = None;
        for (k, line) in lines.iter().enumerate().skip(1) {
            crate::step(1);
            if self.cold_state().no_raw_end.get(&key(line)) == Some(&end_key) {
                break;
            }
            crate::step(line.t().len());
            if let Some(end) = token_end(line.t()) {
                found = Some((k, end));
                break;
            }
        }
        #[cfg(test)]
        crate::check_cache(&found, || {
            lines
                .iter()
                .enumerate()
                .skip(1)
                .find_map(|(k, line)| token_end(line.t()).map(|end| (k, end)))
        });
        if found.is_none() {
            let cs = self.cold_state_mut();
            for line in lines.iter().skip(1) {
                if cs.no_raw_end.insert(key(line), end_key) == Some(end_key) {
                    break;
                }
                cs.kept_sources.push(Rc::clone(&line.src));
            }
            cs.kept_sources.push(Rc::clone(&last.src));
        }
        found
    }
}

/// Splits an HTML start tag into its name and its attributes, with the
/// character references of each value decoded. A name with no value has an
/// empty value.
pub(super) fn tag_parts(tag: &str) -> (&str, Vec<(&str, Text)>) {
    let inner = tag
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim_end_matches('/');
    let name_len = inner.find(char::is_whitespace).unwrap_or(inner.len());
    let name = inner.get(..name_len).unwrap_or("");
    let mut rest = inner
        .get(name_len..)
        .unwrap_or("")
        .trim_start_matches(SPACE);
    let mut attributes = Vec::new();
    while !rest.is_empty() {
        let name_len = rest
            .find(|c: char| c == '=' || c.is_whitespace())
            .unwrap_or(rest.len());
        let key = rest.get(..name_len).unwrap_or("");
        rest = rest.get(name_len..).unwrap_or("").trim_start_matches(SPACE);
        let mut value = "";
        if let Some(r) = rest.strip_prefix('=') {
            let r = r.trim_start_matches(SPACE);
            if let Some(q) = r.chars().next().filter(|c| *c == '"' || *c == '\'') {
                let body = r.get(1..).unwrap_or("");
                let end = body.find(q).unwrap_or(body.len());
                value = body.get(..end).unwrap_or("");
                rest = body.get(end + 1..).unwrap_or("").trim_start_matches(SPACE);
            } else {
                let end = r.find(char::is_whitespace).unwrap_or(r.len());
                value = r.get(..end).unwrap_or("");
                rest = r.get(end..).unwrap_or("").trim_start_matches(SPACE);
            }
        }
        if key.is_empty() {
            break;
        }
        attributes.push((key, crate::inline::decode_entities(value)));
    }
    (name, attributes)
}

/// Parses the attributes of an HTML start tag into an `Attr`. Names do not
/// depend on case; the first `id` and the first `class` count.
pub(crate) fn html_attr(tag: &str) -> Attr {
    let mut attr = Attr::default();
    let (mut id, mut class) = (None, None);
    for (key, value) in tag_parts(tag).1 {
        let key: Text = key.chars().flat_map(char::to_lowercase).collect();
        match key.as_str() {
            "id" => {
                id.get_or_insert(value);
            }
            "class" => {
                class.get_or_insert(value);
            }
            _ => attr.attributes.push((key, value)),
        }
    }
    attr.id = id.unwrap_or_default();
    attr.classes = class
        .unwrap_or_default()
        .split_whitespace()
        .map(Text::new)
        .collect();
    attr
}

/// Writes an HTML start tag again from its parts, as Pandoc does for the
/// tag of an element with Markdown content: each value in double quotes
/// with `&<>"'` escaped, and a name with an empty value alone.
pub(super) fn render_start_tag(tag: &str) -> Text {
    let (name, attributes) = tag_parts(tag);
    let mut out = Text::default();
    out.push('<');
    out.push_str(name);
    for (key, value) in attributes.into_iter().filter(|(k, _)| *k != "markdown") {
        out.push(' ');
        out.push_str(key);
        if value.is_empty() {
            continue;
        }
        out.push_str("=\"");
        for c in value.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&#39;"),
                c => out.push(c),
            }
        }
        out.push('"');
    }
    out.push('>');
    out
}
