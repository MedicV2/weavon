//! Cold block rules split out of `weavon-markdown-core` (definition lists,
//! fenced divs, line blocks, literate Haskell, and raw TeX blocks).

use super::*;
use weavon_ast::MetaValue;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

mod raw_tex;

pub(super) use raw_tex::{raw_tex_commands, tex_block_at};

fn div_closer_scan(
    lines: &[Ln],
    rules: TokenRules,
    mut found: impl FnMut(usize, Option<usize>),
) -> Option<usize> {
    let mut stack: Vec<usize> = vec![0];
    let mut in_fence: Option<(char, usize)> = None;
    let mut raw_end: Option<usize> = None;
    let mut tokens = TokenIndex::default();
    let view = View { lines, at: 0 };
    let mut after_text = false;
    let mut html_divs = 0usize;
    let mut j = 1;
    while let Some(line) = lines.get(j) {
        crate::step(1);
        let mut text = false;
        if let Some((c, n)) = in_fence {
            let tt = line.t().trim_matches(SPACE);
            if tt.len() - tt.trim_start_matches(c).len() >= n && tt.trim_start_matches(c).is_empty()
            {
                in_fence = None;
            }
        } else if let Some(end) = raw_end {
            if j >= end {
                raw_end = None;
            }
        } else if let Some((c, n, _, _)) = fence_open(line.t()) {
            in_fence = Some((c, n));
        } else if html_divs == 0
            && let Some((_, rest)) = div_fence(line.t())
        {
            if rest.trim_end_matches(':').trim_matches(SPACE).is_empty() {
                if let Some(open) = stack.pop() {
                    found(open, Some(j));
                }
                if stack.is_empty() {
                    return Some(j);
                }
            } else if after_text {
                text = true;
            } else {
                stack.push(j);
            }
        } else {
            let covered = tokens.reach(view, j, rules);
            raw_end = (covered > j).then_some(covered);
            let t = line.t().trim_start_matches(' ');
            if rules.raw_html && t.starts_with("<?") && covered > j {
                break;
            }
            if rules.raw_html
                && t.starts_with('<')
                && let Some((name, closing)) = html_tag_name(t)
                && name == "div"
                && let Some(len) = html_tag_len(t)
            {
                if closing {
                    html_divs = html_divs.saturating_sub(1);
                } else if !t.at(..len).ends_with("/>")
                    && !t.at(len..).to_ascii_lowercase().contains("</div")
                {
                    html_divs += 1;
                }
            }
            text = raw_end.is_none()
                && !line.is_blank()
                && !t.starts_with(['#', '>'])
                && !(rules.raw_html && t.starts_with('<'));
        }
        after_text = text;
        j += 1;
    }
    for open in stack {
        found(open, None);
    }
    None
}

impl Cold<'_> {
    pub(super) fn definition_list(
        &mut self,
        lines: &[Ln],
        out: &mut Vec<Block>,
    ) -> Result<Option<usize>> {
        if !self.ext(Extension::DefinitionLists) {
            return Ok(None);
        }
        let mut items = Vec::new();
        // A fence check needs the memo only rarely, so it starts empty.
        let mut fences: Option<FenceMemo> = None;
        let mut j = 0;
        while let Some(term) = lines.get(j) {
            if term.is_blank() {
                break;
            }
            let mut k = j + 1;
            let loose = lines.get(k).is_some_and(|l| l.is_blank());
            if loose {
                k += 1;
            }
            let Some(first) = lines.get(k).and_then(|l| self.def_marker(l.t())) else {
                break;
            };
            // The first definition after a blank line is the caption of a
            // table that follows it: the term is then a paragraph.
            if j == 0
                && loose
                && self.ext(Extension::TableCaptions)
                && lines
                    .get(k)
                    .is_some_and(|l| l.t().trim_start_matches(' ').starts_with(':'))
                && self
                    .without_effects(|p| p.table(lines.get(k..).unwrap_or(&[]), &mut Vec::new()))
                    .is_some()
            {
                return Ok(None);
            }
            let (defs, end) = self.definitions_of_term(lines, k, first, loose, &mut fences)?;
            k = end;
            let term_inlines = self.inline_or_placeholder(Parser::trim_space(term.t()));
            items.push((term_inlines, defs));
            j = k;
        }
        if items.is_empty() {
            return Ok(None);
        }
        out.push(Block::DefinitionList(items));
        Ok(Some(j))
    }

    fn definitions_of_term<'l>(
        &mut self,
        lines: &'l [Ln],
        mut k: usize,
        first: Cow<'l, str>,
        loose: bool,
        fences: &mut Option<FenceMemo>,
    ) -> Result<(Vec<Vec<Block>>, usize)> {
        let mut first_def = Some(first);
        let mut defs = Vec::new();
        while let Some(first) = first_def.take() {
            let first_ln = lines.get(k);
            let n = first_ln.map_or(0, |l| l.n);
            let col = first_ln.map_or(4, |l| {
                let ind = l.indent();
                let after = l.t().get(ind + 1..).unwrap_or("");
                let spaces = indent(after);
                if spaces >= 5 || after.len() == spaces {
                    ind + 2
                } else {
                    ind + 1 + spaces
                }
            });
            let first_entry = match (first_ln, first) {
                (Some(l), Cow::Borrowed(s)) => l.tail(s, n),
                (_, first) => Ln::new(first, n),
            };
            let mut inner = self.take_ln_buf();
            inner.push(first_entry);
            k += 1;
            let mut prev_blank = false;
            let mut had_blank = false;
            while let Some(line) = lines.get(k) {
                if line.is_blank() {
                    inner.push(line.as_empty());
                    prev_blank = true;
                    had_blank = true;
                    k += 1;
                    continue;
                }
                let ind = line.indent();
                if ind >= col {
                    inner.push(line.dedent(col));
                    prev_blank = false;
                    k += 1;
                    continue;
                }
                // A list marker or a code fence with less indentation
                // than the content ends the definition list, as in a
                // list item.
                let lt = line.t();
                let fb = lt.as_bytes().get(ind).copied().unwrap_or(0);
                if prev_blank {
                    break;
                }
                if matches!(fb, b':' | b'~')
                    && let Some(next_def) = self.def_marker(lt)
                {
                    first_def = Some(next_def);
                    break;
                }
                if ((matches!(fb, b'*' | b'+' | b'-')
                    || weavon_markdown_core::block::may_start_ordered_list(lt.as_bytes(), ind, fb))
                    && !is_hrule(lt)
                    && self.marker(lt, None).is_some())
                    || !had_blank
                        && matches!(fb, b'`' | b'~')
                        && fence_open(lt).is_some()
                        && self
                            .fenced_code(
                                lines.get(k..).unwrap_or(&[]),
                                k,
                                fences.get_or_insert_with(FenceMemo::default),
                                &mut Vec::new(),
                            )
                            .is_some()
                {
                    break;
                }
                inner.push(line.tail(lt.trim_start_matches(SPACE), line.n));
                k += 1;
            }
            let preserve_blank = !loose
                && inner.last().is_some_and(|l| l.is_blank())
                && inner
                    .iter()
                    .rev()
                    .find(|l| !l.is_blank())
                    .is_some_and(|l| ends_with_space_break(l.t()));
            while inner.last().is_some_and(|l| l.is_blank()) && !loose {
                inner.pop();
            }
            if preserve_blank {
                inner.push(Ln::new("", 0));
            }
            let k_back = {
                let mut b = k;
                while b > 0 && lines.get(b - 1).is_some_and(|l| l.is_blank()) {
                    b -= 1;
                }
                b
            };
            let blocks = if inner.len() == 1
                && self.depth + 8 < self.max_depth
                && !self.has_spans
                && !self.ext(Extension::RebaseRelativePaths)
                && let Some(only) = inner.first()
                && !only.is_blank()
                && only.indent() < 4
                && (only.flags() & (LN_HAS_LT | LN_HAS_BSLASH | LN_HAS_EAGER_BLOCKER)) == 0
                && let only_t = only.t()
                && !ends_with_space_break(only_t)
                && let only_ind = only.indent()
                && let Some(&b0) = only_t.as_bytes().get(only_ind)
                && b0.is_ascii_alphabetic()
                && (!weavon_markdown_core::block::may_start_ordered_list(
                    only_t.as_bytes(),
                    only_ind,
                    b0,
                ) || self.marker(only_t, None).is_none())
            {
                let trimmed = Parser::trim_start_space(only_t);
                let inlines = self
                    .try_parse_plain_inlines(trimmed)
                    .unwrap_or_else(|| self.parse_inlines_skip_plain(trimmed));
                self.put_ln_buf(inner);
                vec![Block::Plain(inlines)]
            } else {
                // A definition is a list item: a list marker ends its
                // paragraph, and a nested ordered list starts at 1.
                let saved = std::mem::replace(&mut self.in_list, true);
                let blocks = self.blocks(&inner);
                self.in_list = saved;
                self.put_ln_buf(inner);
                let mut blocks = blocks?;
                if !loose {
                    for block in &mut blocks {
                        if let Block::Para(xs) = block {
                            *block = Block::Plain(std::mem::take(xs));
                        }
                    }
                }
                blocks
            };
            defs.push(blocks);
            if first_def.is_none() {
                let next_def = lines.get(k).and_then(|l| self.def_marker(l.t()));
                if next_def.is_some() {
                    first_def = next_def;
                } else {
                    let mut b = k_back;
                    while lines.get(b).is_some_and(|l| l.is_blank()) {
                        b += 1;
                    }
                    k = b;
                    first_def = lines.get(b).and_then(|l| self.def_marker(l.t()));
                }
            }
        }
        Ok((defs, k))
    }

    pub(super) fn line_block(&mut self, lines: &[Ln], out: &mut Vec<Block>) -> Option<usize> {
        if !self.ext(Extension::LineBlocks) {
            return None;
        }
        let first = lines.first()?;
        if !(first.t() == "|" || first.t().starts_with("| ")) {
            return None;
        }
        let mut entries: Vec<Text> = Vec::new();
        let mut j = 0;
        while let Some(line) = lines.get(j) {
            crate::step(1);
            if line.t() == "|" || line.t().starts_with("| ") {
                if self.no_final_newline && j + 1 == lines.len() {
                    break;
                }
                let text = line.t().get(1..).unwrap_or("");
                let text = text.strip_prefix(' ').unwrap_or(text);
                entries.push(text_from(text));
            } else if line.t().starts_with(' ') && !line.is_blank() && !entries.is_empty() {
                if let Some(last) = entries.last_mut() {
                    last.push(' ');
                    last.push_str(line.t());
                }
            } else {
                break;
            }
            j += 1;
        }
        let mut result = Vec::new();
        for entry in entries {
            let spaces = indent(&entry);
            let mut inlines = Vec::new();
            if spaces > 0 {
                let mut nbsp = Text::with_capacity(spaces * 2);
                for _ in 0..spaces {
                    nbsp.push('\u{a0}');
                }
                inlines.push(Inline::Str(nbsp));
            }
            let rest = entry.get(spaces..).unwrap_or("");
            // A line ends without a line break, so its final backslash is
            // text and not an escaped line break.
            if ends_with_escape(rest) {
                inlines.push(self.placeholder(&weavon_ast::join_text!(rest, "\\")));
            } else if !rest.is_empty() {
                inlines.push(self.placeholder(rest));
            }
            result.push(inlines);
        }
        out.push(Block::LineBlock(result));
        Some(j)
    }

    pub(super) fn fenced_div(
        &mut self,
        lines: &[Ln],
        out: &mut Vec<Block>,
    ) -> Result<Option<usize>> {
        if !self.ext(Extension::FencedDivs) {
            return Ok(None);
        }
        let Some(first) = lines.first() else {
            return Ok(None);
        };
        let Some((_, info)) = div_fence(first.t()) else {
            return Ok(None);
        };
        let info = info.trim_end_matches(':').trim_matches(SPACE);
        if info.is_empty() {
            return Ok(None);
        }
        let attr = if info.starts_with('{') {
            match self.parse_attr(info) {
                Some(attr) => attr,
                None if !info.contains(char::is_whitespace) => {
                    Attr::new("", vec![text_from(info)], vec![])
                }
                None => return Ok(None),
            }
        } else if !info.contains(char::is_whitespace) {
            Attr::new("", vec![text_from(info)], vec![])
        } else {
            return Ok(None);
        };
        let closer = self.div_closer(lines);
        let closed = closer.is_some();
        let j = closer.map_or(lines.len(), |c| c + 1);
        let inner_end = if closed { j - 1 } else { lines.len() };
        let inner = lines.get(1..inner_end).unwrap_or(&[]);
        let saved = std::mem::replace(&mut self.in_list, false);
        // An unclosed div ends where the lines end (oracle: `- ::: d`, `x`,
        // `- y` gives a `Plain`).
        let end_blank = closed || self.end_blank;
        let saved_div = std::mem::replace(&mut self.in_fenced_div, true);
        self.cover_tokens(lines, 0);
        let blocks = self.blocks_open(inner, end_blank);
        self.in_fenced_div = saved_div;
        self.in_list = saved;
        if !closed {
            let open = self.pos(first.n);
            let close = self.pos(self.end_line);
            self.warn(LogMessage::UnclosedDiv(open, close));
        }
        out.push(Block::div(attr, blocks?));
        Ok(Some(if closed { j } else { lines.len() }))
    }

    /// Returns the index of the fence that closes the div whose opening fence
    /// is `lines[0]`. One pass with a stack of open fences finds the closer of
    /// each opener in it, so a nested div does not search again.
    fn div_closer(&mut self, lines: &[Ln]) -> Option<usize> {
        let first = lines.first()?;
        let rules = self.token_rules(true);
        let key = |line: &Ln| (line.src_id(), line.text_start());
        // An answer holds for a slice that ends at the same line or before
        // it: a closer inside the slice, or no closer up to its end.
        let cached =
            self.cold_state().div_close.get(&key(first)).and_then(
                |&(distance, rest)| match distance {
                    Some(d) => (d < lines.len()).then_some(Some(d)),
                    None => (lines.len() <= rest).then_some(None),
                },
            );
        let found = match cached {
            Some(distance) => distance,
            None => {
                let mut results = Vec::new();
                let found =
                    div_closer_scan(lines, rules, |open, close| results.push((open, close)));
                let cs = self.cold_state_mut();
                for (open, close) in results {
                    if let Some(line) = lines.get(open) {
                        cs.kept_sources.push(Rc::clone(&line.src));
                        let rest = lines.len() - open;
                        cs.div_close
                            .insert(key(line), (close.map(|c| c - open), rest));
                    }
                }
                found
            }
        };
        #[cfg(test)]
        crate::check_cache(&found, || div_closer_scan(lines, rules, |_, _| {}));
        found
    }

    /// Returns the index of the line of `lines` that ends a TeX environment
    /// that the paragraph lines `range` leave open: the first line below
    /// them with its `\end`.
    pub(super) fn open_tex_end(&mut self, lines: &[Ln], range: Range<usize>) -> Option<usize> {
        if !self.ext(Extension::RawTex) {
            return None;
        }
        let (start, end) = (range.start, range.end);
        let slice = lines.get(range)?;
        if !slice
            .iter()
            .any(|l| l.has_bslash() && l.t().contains("\\begin{"))
        {
            return None;
        }
        let text: Vec<&str> = slice.iter().map(|l| l.t()).collect();
        let text = text.join("\n");
        crate::step(text.len());
        let (at, name) = text.match_indices("\\begin{").find_map(|(k, _)| {
            let rest = text.get(k + 7..)?;
            let name = rest.get(..rest.find('}')?)?;
            let marker = format!("\\end{{{name}}}");
            (!name.is_empty() && !rest.contains(&marker)).then(|| (k, text_from(name)))
        })?;
        let after = text
            .get(at + "\\begin{}".len() + name.len()..)
            .unwrap_or("");
        if !checks_nesting(&name, after) {
            return self
                .cold_state_mut()
                .raw_ends
                .first_tex_end(lines, end + 1, &name);
        }
        // The content of the environment holds only whole environments
        // (oracle: `\begin{center}`, `\begin{quote}`, `\end{center}`, ``,
        // `\end{quote}` gives two paragraphs).
        let line = text.get(..at)?.matches('\n').count();
        let byte = at - text.get(..at)?.rfind('\n').map_or(0, |k| k + 1);
        let open = (start + line, byte);
        let (close, _) =
            self.cold_state_mut()
                .raw_ends
                .tex_env_end(lines, lines.len(), open, &name)?;
        (close > end).then_some(close)
    }

    pub(super) fn literate_code(&mut self, lines: &[Ln], out: &mut Vec<Block>) -> Option<usize> {
        if !self.ext(Extension::LiterateHaskell) {
            return None;
        }
        let first = lines.first()?;
        let t = first.t();
        if let Some(track) = t.chars().next().filter(|c| matches!(c, '>' | '<'))
            && (track == '>'
                || t.get(1..)
                    .is_none_or(|r| r.is_empty() || r.starts_with(' ')))
        {
            let mut body = Vec::new();
            let mut j = 0;
            while let Some(rest) = lines.get(j).and_then(|l| l.t().strip_prefix(track)) {
                crate::step(1);
                body.push(rest.strip_prefix(' ').unwrap_or(rest));
                j += 1;
            }
            if lines.get(j).is_some_and(|l| !l.is_blank()) {
                return None;
            }
            let classes = if track == '>' {
                vec!["haskell".into_text(), "literate".into_text()]
            } else {
                vec!["haskell".into_text()]
            };
            out.push(Block::code_block(
                Attr::new("", classes, vec![]),
                Text::new(body.join("\n")),
            ));
            return Some(j);
        }
        if first.indent() > 3
            || !t
                .trim_start_matches(' ')
                .strip_prefix("\\begin{code}")
                .is_some_and(blank)
        {
            return None;
        }
        let (end_line, end) = self.marker_below(lines, "\\end{code}")?;
        let last = lines.get(end_line)?.t();
        if !blank(last.get(end + "\\end{code}".len()..)?) {
            return None;
        }
        let mut body: Vec<&str> = lines
            .get(1..end_line)
            .unwrap_or(&[])
            .iter()
            .map(Ln::t)
            .collect();
        body.push(last.get(..end)?);
        let body = body.join("\n");
        let classes = vec!["haskell".into_text(), "literate".into_text()];
        out.push(Block::code_block(
            Attr::new("", classes, vec![]),
            text_from(body.trim_end_matches('\n')),
        ));
        Some(end_line + 1)
    }

    /// Finds the first `marker` after `lines[0]`: the line and the byte
    /// position. A search that finds none marks each line that it read, so
    /// that a later search from there stops at once.
    fn marker_below(&mut self, lines: &[Ln], marker: &str) -> Option<(usize, usize)> {
        let last = lines.last()?;
        let end_key = (last.src_id(), last.text_start());
        let key = |line: &Ln| (line.src_id(), line.text_start(), text_from(marker));
        for (k, line) in lines.iter().enumerate().skip(1) {
            crate::step(1);
            if self.cold_state().no_marker_below.get(&key(line)) == Some(&end_key) {
                return None;
            }
            crate::step(line.t().len());
            if let Some(end) = line.t().find(marker) {
                return Some((k, end));
            }
        }
        let cs = self.cold_state_mut();
        for line in lines.iter().skip(1) {
            cs.no_marker_below.insert(key(line), end_key);
            cs.kept_sources.push(Rc::clone(&line.src));
        }
        None
    }
}

fn title_block_authors(field: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(field.trim_matches(SPACE));
    std::iter::from_fn(move || {
        let s = rest?;
        match s.find([';', '\n']) {
            Some(k) => {
                let after = s.get(k + 1..).unwrap_or("");
                rest = Some(if s.get(k..k + 1) == Some(";") {
                    after.trim_start_matches(SPACE)
                } else {
                    after
                });
                Some(s.get(..k).unwrap_or("").trim_matches(SPACE))
            }
            None => {
                rest = None;
                Some(s.trim_matches(SPACE))
            }
        }
    })
}

impl Cold<'_> {
    pub(crate) fn title_block(&mut self, lines: &[Ln]) -> usize {
        let mut fields: Vec<Text> = Vec::new();
        let mut i = 0;
        while let Some(line) = lines.get(i) {
            let Some(rest) = line.t().strip_prefix('%') else {
                break;
            };
            let mut field = text_from(rest.trim_matches(SPACE));
            i += 1;
            while let Some(next) = lines.get(i) {
                if next.t().starts_with(' ') && !next.is_blank() {
                    field.push('\n');
                    field.push_str(next.t().trim_matches(SPACE));
                    i += 1;
                } else {
                    break;
                }
            }
            fields.push(field);
        }
        if fields.is_empty() || fields.len() > 3 {
            return 0;
        }
        while lines.get(i).is_some_and(|l| l.is_blank()) {
            i += 1;
        }
        let mut it = fields.into_iter();
        if let Some(title) = it.next()
            && !title.is_empty()
        {
            let value = MetaValue::MetaInlines(vec![self.placeholder(&title)]);
            self.meta.insert("title", value);
        }
        if let Some(authors) = it.next() {
            let list = title_block_authors(&authors)
                .map(|a| MetaValue::MetaInlines(vec![self.placeholder(a)]))
                .collect();
            self.meta.insert("author", MetaValue::MetaList(list));
        }
        if let Some(date) = it.next()
            && !date.is_empty()
        {
            let value = MetaValue::MetaInlines(vec![self.placeholder(&date)]);
            self.meta.insert("date", value);
        }
        i
    }

    pub(crate) fn mmd_title_block(&mut self, lines: &[Ln]) -> usize {
        let mut i = 0;
        let mut fields: Vec<(Text, Text)> = Vec::new();
        while let Some(line) = lines.get(i) {
            if line.is_blank() {
                break;
            }
            if line.t().starts_with([' ', '\t']) {
                if let Some(last) = fields.last_mut() {
                    last.1.push('\n');
                    last.1.push_str(line.t().trim_matches(SPACE));
                    i += 1;
                    continue;
                }
                return 0;
            }
            let Some((key, value)) = line.t().split_once(':') else {
                return 0;
            };
            if key.is_empty()
                || !key
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == ' ' || c == '_' || c == '-')
            {
                return 0;
            }
            let key: Text = key
                .chars()
                .filter(|c| !c.is_whitespace())
                .flat_map(char::to_lowercase)
                .collect();
            fields.push((key, text_from(value.trim_matches(SPACE))));
            i += 1;
        }
        if fields.is_empty() {
            return 0;
        }
        for (key, value) in fields {
            let value = MetaValue::MetaInlines(vec![self.placeholder(&value)]);
            self.meta.insert(key, value);
        }
        i
    }

    pub(crate) fn abbreviation(&mut self, lines: &[Ln]) -> Option<usize> {
        if !self.ext(Extension::Abbreviations) {
            return None;
        }
        let first = lines.first()?;
        let rest = first.t().strip_prefix("*[")?;
        let close = rest.find("]:")?;
        if close == 0 {
            return None;
        }
        Some(1)
    }
}
