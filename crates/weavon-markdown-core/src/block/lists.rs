use super::*;
use weavon_core::shared::text_from;

/// Tells whether `t` starts with an example marker (`(@)`, `@x.`, `(@x)`)
/// and a space or the line end.
fn is_example_marker(t: &str) -> bool {
    let (paren, body) = match t.strip_prefix('(') {
        Some(rest) => (true, rest),
        None => (false, t),
    };
    let Some(label) = body
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .strip_prefix('@')
    else {
        return false;
    };
    let rest = label.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_' || c == '-');
    let after = if paren {
        rest.strip_prefix(')')
    } else {
        rest.strip_prefix(['.', ')'])
    };
    after.is_some_and(|a| a.is_empty() || a.starts_with(' '))
}

/// A list marker at the start of a line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ListKind {
    Bullet,
    Ordered(ListNumberStyle, ListNumberDelim),
}

pub struct Marker {
    pub kind: ListKind,
    pub start: i64,
    pub label: Option<Text>,
    /// An example marker with a number before `@`: `start` is its number.
    numbered: bool,
    /// The column of the item content.
    pub content: usize,
    /// The text of the first line after the marker.
    /// The byte offset in the line where the item text starts.
    rest_from: usize,
}

impl Parser {
    pub fn marker(&self, s: &str, expected: Option<ListKind>) -> Option<Marker> {
        self.marker_with(s, expected, self.ext(Extension::FancyLists))
    }

    /// Tells whether `s` starts with a marker of `fancy_lists` or
    /// `example_lists` that the flavor does not read as a list marker. Such
    /// a line ends a list item, and with `lists_without_preceding_blankline`
    /// a paragraph. A number with one parenthesis (`1)`) is no such marker.
    pub fn foreign_marker(&self, s: &str) -> bool {
        if indent(s) > 3 || self.marker(s, None).is_some() {
            return false;
        }
        let fancy = !self.ext(Extension::FancyLists)
            && self.marker_with(s, None, true).is_some_and(|m| {
                m.kind != ListKind::Ordered(ListNumberStyle::Decimal, ListNumberDelim::OneParen)
            });
        fancy
            || (!self.ext(Extension::ExampleLists)
                && is_example_marker(s.trim_start_matches(SPACE)))
    }

    /// Reads a list marker; `fancy` allows the markers of `fancy_lists`.
    fn marker_with(&self, s: &str, expected: Option<ListKind>, fancy: bool) -> Option<Marker> {
        let ind = indent(s);
        let t = s.get(ind..)?;
        let &b0 = t.as_bytes().first()?;
        let (kind, start, label, width) = if matches!(b0, b'*' | b'+' | b'-') {
            if expected.is_some_and(|k| k != ListKind::Bullet) {
                return None;
            }
            (ListKind::Bullet, 1, None, 1)
        } else {
            if expected == Some(ListKind::Bullet) {
                return None;
            }
            self.ordered_marker(t, fancy, expected)?
        };
        let after = t.get(width..)?;
        let spaces = indent(after);
        let rest_text = after.get(spaces..)?;
        if !rest_text.is_empty() && spaces == 0 {
            return None;
        }
        // A capital letter and a period need two spaces after them, also a
        // numeral with the value of one letter (oracle probes: `IIIII. a` is
        // a paragraph).
        if let ListKind::Ordered(
            ListNumberStyle::UpperAlpha | ListNumberStyle::UpperRoman,
            ListNumberDelim::Period,
        ) = kind
            && (width == 2 || matches!(start, 5 | 10 | 50 | 100 | 500 | 1000))
            && spaces < 2
            && !rest_text.is_empty()
        {
            return None;
        }
        // `p. 3` is a page reference, not a list item, when `p.` is an
        // abbreviation (black-box tests: only `p` followed by one space and a
        // digit; `n. 3`, `p. a` and `p.  3` are list items).
        if let ListKind::Ordered(ListNumberStyle::LowerAlpha, ListNumberDelim::Period) = kind
            && t.starts_with("p.")
            && spaces == 1
            && rest_text.starts_with(|c: char| c.is_ascii_digit())
            && self.abbreviations.contains("p.")
        {
            return None;
        }
        let base = ind + width;
        let text_from = s.len() - rest_text.len();
        let (content, rest_from) = if rest_text.is_empty() {
            (base + spaces.max(1), s.len())
        } else if spaces >= 5 {
            (base + 1, text_from - (spaces - 1))
        } else {
            (base + spaces, text_from)
        };
        let content = if self.ext(Extension::FourSpaceRule) {
            content.max(4)
        } else {
            content
        };
        let numbered = matches!(kind, ListKind::Ordered(ListNumberStyle::Example, _))
            && t.trim_start_matches('(')
                .starts_with(|c: char| c.is_ascii_digit());
        Some(Marker {
            kind,
            start,
            label,
            numbered,
            content,
            rest_from,
        })
    }

    fn ordered_marker(
        &self,
        t: &str,
        fancy: bool,
        expected: Option<ListKind>,
    ) -> Option<(ListKind, i64, Option<Text>, usize)> {
        let tb = t.as_bytes();
        let &first_b = tb.first()?;
        // Fast reject for ordinary prose lines starting with non-marker words.
        if first_b.is_ascii_alphabetic() {
            if !fancy {
                return None;
            }
            let next_b = tb.get(1).copied().unwrap_or(0);
            if !matches!(next_b, b'.' | b')')
                && !matches!(
                    first_b,
                    b'i' | b'v'
                        | b'x'
                        | b'l'
                        | b'c'
                        | b'd'
                        | b'm'
                        | b'I'
                        | b'V'
                        | b'X'
                        | b'L'
                        | b'C'
                        | b'D'
                        | b'M'
                )
            {
                return None;
            }
        } else if !first_b.is_ascii_digit() && !matches!(first_b, b'(' | b'#' | b'@') {
            return None;
        }
        let (paren, body) = match t.strip_prefix('(') {
            Some(rest) if fancy => (true, rest),
            _ => (false, t),
        };
        // The token has ASCII characters only, so its byte count is its
        // character count.
        let body_bytes = body.as_bytes();
        let mut token_len = 0usize;
        while token_len < body_bytes.len() {
            let b = body_bytes[token_len];
            if b.is_ascii_alphanumeric() || matches!(b, b'#' | b'@' | b'_' | b'-') {
                token_len += 1;
            } else {
                break;
            }
        }
        let token = body.get(..token_len)?;
        let delim_byte = *body_bytes.get(token_len)?;
        let delim = match (paren, delim_byte) {
            (true, b')') => ListNumberDelim::TwoParens,
            (false, b')') if fancy => ListNumberDelim::OneParen,
            (false, b'.') => ListNumberDelim::Period,
            _ => return None,
        };
        let width = usize::from(paren) + token_len + 1;
        use ListNumberStyle::*;
        // At most two styles fit one token (a roman numeral and a letter).
        let mut candidates = Candidates::default();
        if !token.is_empty() && token.chars().all(|c| c.is_ascii_digit()) {
            // Pandoc reads the number as a machine integer, which wraps.
            let n = token.bytes().fold(0i64, |acc, b| {
                acc.wrapping_mul(10).wrapping_add(i64::from(b - b'0'))
            });
            candidates.push((Decimal, n, None));
        } else if token == "#" && (fancy || delim == ListNumberDelim::Period) {
            candidates.push((DefaultStyle, 1, None));
        } else if !fancy {
            return None;
        } else if let Some((number, label)) = token.split_once('@')
            && number.bytes().all(|b| b.is_ascii_digit())
        {
            if !self.ext(Extension::ExampleLists)
                || !label
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
            {
                return None;
            }
            // A number before `@` sets the number of the example.
            let n = if number.is_empty() {
                1
            } else {
                number.bytes().fold(0i64, |acc, b| {
                    acc.wrapping_mul(10).wrapping_add(i64::from(b - b'0'))
                })
            };
            candidates.push((Example, n, Some(text_from(label))));
        } else {
            let mut chars = token.chars();
            let single = match (chars.next(), chars.next()) {
                (Some(c), None) => Some(c),
                _ => None,
            };
            if let Some(v) = parse_roman_numeral(token) {
                let v = i64::try_from(v).unwrap_or(i64::MAX);
                if token.chars().all(|c| c.is_ascii_lowercase()) {
                    candidates.push((LowerRoman, v, None));
                } else if token.chars().all(|c| c.is_ascii_uppercase()) {
                    candidates.push((UpperRoman, v, None));
                }
            }
            if let Some(c) = single {
                let v =
                    i64::from(u32::from(c.to_ascii_lowercase())) - i64::from(u32::from('a')) + 1;
                if c.is_ascii_lowercase() {
                    candidates.push((LowerAlpha, v, None));
                } else if c.is_ascii_uppercase() {
                    candidates.push((UpperAlpha, v, None));
                }
                if !matches!(c.to_ascii_lowercase(), 'i') {
                    candidates.reverse();
                }
            }
        }
        let style_of = |style: ListNumberStyle| {
            if fancy && style == DefaultStyle && delim == ListNumberDelim::Period {
                ListKind::Ordered(DefaultStyle, ListNumberDelim::DefaultDelim)
            } else if fancy {
                ListKind::Ordered(style, delim)
            } else {
                ListKind::Ordered(DefaultStyle, ListNumberDelim::DefaultDelim)
            }
        };
        let chosen = match expected {
            Some(kind) => candidates
                .into_items()
                .find(|(style, _, _)| same_list(style_of(*style), kind))?,
            None => candidates.into_items().next()?,
        };
        let (style, start, label) = chosen;
        let kind = style_of(style);
        Some((kind, start, label, width))
    }

    pub fn list(
        &mut self,
        lines: &[Ln],
        bullets: bool,
        out: &mut Vec<Block>,
    ) -> Result<Option<usize>> {
        let Some(first) = lines.first() else {
            return Ok(None);
        };
        if is_hrule(first.t()) || first.indent() > 3 {
            return Ok(None);
        }
        let Some(marker) = self.marker(first.t(), None) else {
            return Ok(None);
        };
        if (marker.kind == ListKind::Bullet) != bullets {
            return Ok(None);
        }
        // An ordered list inside a list item must start at 1.
        if self.in_list && matches!(marker.kind, ListKind::Ordered(..)) && marker.start != 1 {
            return Ok(None);
        }
        if lines.get(1).is_none_or(|l| l.is_blank())
            && let Some(n) = self.nested_list_line(lines, out)?
        {
            return Ok(Some(n));
        }
        let kind = marker.kind;
        let attrs = ListAttributes {
            start: if self.ext(Extension::Startnum) {
                marker.start
            } else {
                1
            },
            style: match kind {
                ListKind::Ordered(style, _) => style,
                ListKind::Bullet => ListNumberStyle::DefaultStyle,
            },
            delim: match kind {
                ListKind::Ordered(_, delim) => delim,
                ListKind::Bullet => ListNumberDelim::DefaultDelim,
            },
        };
        let mut items: Vec<Vec<Block>> = Vec::new();
        let is_example = matches!(kind, ListKind::Ordered(ListNumberStyle::Example, _));
        let mut raw_items: Vec<(Vec<Ln>, Option<u32>)> = Vec::new();
        let mut item_buf = if is_example {
            Vec::new()
        } else {
            self.take_ln_buf()
        };
        // A fence check needs the memo only rarely, so it starts empty.
        let mut fences: Option<FenceMemo> = None;
        let mut j = 0;
        let mut current = Some(marker);
        let mut first_example = None;
        while let Some(m) = current.take() {
            let start_line = lines.get(j).map_or(0, |l| l.n);
            if let ListKind::Ordered(ListNumberStyle::Example, _) = m.kind {
                let number = self.example_number(&m, start_line);
                if first_example.is_none() {
                    first_example = Some(number);
                }
            }
            let item_text = lines
                .get(j)
                .and_then(|l| l.t().get(m.rest_from..))
                .unwrap_or("");
            let first_entry = match lines.get(j) {
                Some(line) => line.tail(item_text, start_line),
                None => Ln::new(item_text, start_line),
            };
            let mut item_owned = Vec::new();
            let item: &mut Vec<Ln> = if is_example {
                item_owned.push(first_entry);
                &mut item_owned
            } else {
                item_buf.clear();
                item_buf.push(first_entry);
                &mut item_buf
            };
            (j, current) = self.item_lines(lines, j + 1, &m, kind, item, &mut fences);
            // An unclosed div of the item closes at the line after it, also
            // when that line is the closing tag that cut the lines (oracle:
            // `<div>`, `- <div>`, `</div>` reports line 3).
            let next_line = lines.get(j).map(|l| l.n).or(self.cut_line);
            if is_example {
                raw_items.push((item_owned, next_line));
            } else if item_buf.len() == 1
                && self.depth + 8 < self.max_depth
                && !self.has_spans
                && !self.ext(Extension::RebaseRelativePaths)
                && let Some(only) = item_buf.first()
                && !only.is_blank()
                && only.indent() < 4
                && (only.flags() & (LN_HAS_LT | LN_HAS_BSLASH | LN_HAS_EAGER_BLOCKER)) == 0
                && let only_t = only.t()
                && !ends_with_space_break(only_t)
                && let only_ind = only.indent()
                && let Some(&b0) = only_t.as_bytes().get(only_ind)
                && b0.is_ascii_alphabetic()
                && (!may_start_ordered_list(only_t.as_bytes(), only_ind, b0)
                    || self.marker(only_t, None).is_none())
            {
                let trimmed = Self::trim_start_space(only_t);
                let inlines = self
                    .try_parse_plain_inlines(trimmed)
                    .unwrap_or_else(|| self.parse_inlines_skip_plain(trimmed));
                items.push(vec![Block::Plain(inlines)]);
            } else {
                match self.item_blocks(&item_buf, next_line) {
                    Ok(blocks) => items.push(blocks),
                    Err(err) => {
                        self.put_ln_buf(item_buf);
                        return Err(err);
                    }
                }
            }
            if current.is_none() {
                break;
            }
        }
        if !is_example {
            self.put_ln_buf(item_buf);
        } else {
            for (item, next_line) in raw_items {
                items.push(self.item_blocks(&item, next_line)?);
            }
        }
        self.finish_list(items, kind, attrs, first_example, out);
        Ok(Some(j))
    }

    #[inline]
    fn example_number(&mut self, m: &Marker, start_line: u32) -> i64 {
        let known = m
            .label
            .as_ref()
            .and_then(|label| self.examples.get(label).map(|&(number, _)| number));
        match known {
            Some(n) => n,
            None => {
                self.example_count = if m.numbered {
                    m.start
                } else {
                    self.example_count.wrapping_add(1)
                };
                if let Some(label) = &m.label
                    && !label.is_empty()
                {
                    let defined_on = if start_line == 0 {
                        self.source_line
                    } else {
                        start_line
                    };
                    self.examples
                        .insert(label.clone(), (self.example_count, defined_on));
                }
                self.example_count
            }
        }
    }

    #[inline]
    fn item_lines(
        &mut self,
        lines: &[Ln],
        mut j: usize,
        m: &Marker,
        kind: ListKind,
        item: &mut Vec<Ln>,
        fences: &mut Option<FenceMemo>,
    ) -> (usize, Option<Marker>) {
        let mut next = None;
        let mut prev_blank = false;
        let mut initial_paragraph = true;
        while let Some(line) = lines.get(j) {
            crate::step(1);
            if line.is_blank() {
                item.push(line.as_empty());
                prev_blank = true;
                initial_paragraph = false;
                j += 1;
                continue;
            }
            // Oracle probes: after `100. one` and a blank line, 4 spaces
            // start a code block after the list and 5 spaces continue
            // the item. With `four_space_rule`, 4 spaces always continue
            // the item. An example item (`(@x)`) needs 4 spaces at most.
            let content = if self.ext(Extension::FourSpaceRule) {
                4
            } else {
                match m.kind {
                    ListKind::Ordered(ListNumberStyle::Example, _) => m.content.min(4),
                    _ => m.content,
                }
            };
            let ind = line.indent();
            if ind >= content {
                // An indented list or definition marker ends the initial
                // paragraph. Later lines can continue the outer item.
                if initial_paragraph {
                    let text = line.t().get(ind..).unwrap_or("");
                    initial_paragraph = !self.list_marker_line(text, true);
                }
                item.push(line.dedent(content));
                prev_blank = false;
                j += 1;
                continue;
            }
            if ind <= 3 {
                let lt = line.t();
                let fb = lt.as_bytes().get(ind).copied().unwrap_or(0);
                let is_bullet_char = matches!(fb, b'*' | b'+' | b'-');
                let maybe_ordered =
                    !is_bullet_char && may_start_ordered_list(lt.as_bytes(), ind, fb);
                if (is_bullet_char || maybe_ordered) && !is_hrule(lt) {
                    if (kind == ListKind::Bullet) == is_bullet_char
                        && let Some(next_m) = self.marker(lt, Some(kind))
                    {
                        if !(self.no_final_newline && j + 1 == lines.len()) {
                            next = Some(next_m);
                        }
                        break;
                    }
                    if kind != ListKind::Bullet
                        && (is_bullet_char || maybe_ordered)
                        && self.marker(lt, None).is_some()
                    {
                        break;
                    }
                    if kind == ListKind::Bullet && maybe_ordered && self.marker(lt, None).is_some()
                    {
                        break;
                    }
                }
            }
            if prev_blank {
                break;
            }
            // A fence can interrupt the initial paragraph of a list item.
            if initial_paragraph
                && fence_open(line.t()).is_some()
                && self
                    .fenced_code(
                        lines.get(j..).unwrap_or(&[]),
                        j,
                        fences.get_or_insert_with(FenceMemo::default),
                        &mut Vec::new(),
                    )
                    .is_some()
            {
                break;
            }
            if matches!(
                line.t().as_bytes().get(ind).copied().unwrap_or(0),
                b':' | b'~'
            ) && self.def_marker(line.t()).is_some()
                || self.foreign_marker(line.t())
            {
                break;
            }
            // A lazy line keeps its spaces, so it is not a setext underline.
            item.push(line.dedent(0));
            j += 1;
        }
        (j, next)
    }

    fn item_blocks(&mut self, item: &[Ln], next_line: Option<u32>) -> Result<Vec<Block>> {
        let saved = std::mem::replace(&mut self.in_list, true);
        let end_line = self.end_line;
        let cut_line = self.cut_line.take();
        self.end_line = next_line.unwrap_or(end_line);
        let blocks = self.blocks(item);
        self.in_list = saved;
        self.end_line = end_line;
        self.cut_line = cut_line;
        blocks
    }

    #[inline]
    fn finish_list(
        &mut self,
        mut items: Vec<Vec<Block>>,
        kind: ListKind,
        mut attrs: ListAttributes,
        first_example: Option<i64>,
        out: &mut Vec<Block>,
    ) {
        // Oracle probes: only a paragraph that a blank line ends makes the
        // list loose, not a blank line after a raw HTML block, a nested list
        // or a code block. Blank lines at the end of the list do not count.
        let count = items.len();
        let loose = items.iter().enumerate().any(|(k, blocks)| {
            blocks.iter().enumerate().any(|(i, b)| {
                matches!(b, Block::Para(_)) && (k + 1 < count || i + 1 < blocks.len())
            })
        });
        for blocks in &mut items {
            if loose {
                for block in blocks.iter_mut() {
                    if let Block::Plain(xs) = block {
                        *block = Block::Para(std::mem::take(xs));
                    }
                }
            }
            self.task_box(blocks);
        }
        if let Some(n) = first_example {
            attrs.start = n;
        }
        compactify(&mut items);
        out.push(match kind {
            ListKind::Bullet => Block::BulletList(items),
            ListKind::Ordered(..) => Block::ordered_list(attrs, items),
        });
    }

    /// Parses a single line with nested list markers (`- - - a`) at once,
    /// so that the line is not copied again for each level.
    fn nested_list_line(&mut self, lines: &[Ln], out: &mut Vec<Block>) -> Result<Option<usize>> {
        let Some(first) = lines.first() else {
            return Ok(None);
        };
        // The line must hold the whole list: after the blank lines, a line
        // with spaces or a marker can continue an item or start a sibling.
        let next = lines.iter().skip(1).find(|l| !l.is_blank());
        if lines.get(1).is_some_and(|l| !l.is_blank())
            || (lines.len() >= 2 && ends_with_space_break(first.t()))
            || next.is_some_and(|l| l.indent() > 0 || self.marker(l.t(), None).is_some())
            || self.ext(Extension::TaskLists) && first.t().contains('[')
        {
            return Ok(None);
        }
        let budget = self.max_depth.saturating_sub(self.depth).max(1);
        let mut levels: Vec<(ListKind, ListAttributes)> = Vec::new();
        let mut rest = first.t();
        while levels.len() < budget && !is_hrule(rest) && indent(rest) <= 3 {
            let Some(m) = self.marker(rest, None) else {
                break;
            };
            if let ListKind::Ordered(ListNumberStyle::Example, _) = m.kind {
                break;
            }
            // A nested ordered list on the marker line must start at 1.
            if !levels.is_empty() && matches!(m.kind, ListKind::Ordered(..)) && m.start != 1 {
                break;
            }
            let attrs = match m.kind {
                ListKind::Bullet => ListAttributes::default(),
                ListKind::Ordered(style, delim) => ListAttributes {
                    start: if self.ext(Extension::Startnum) {
                        m.start
                    } else {
                        1
                    },
                    style,
                    delim,
                },
            };
            levels.push((m.kind, attrs));
            rest = rest.get(m.rest_from..).unwrap_or("");
            if rest.is_empty() {
                break;
            }
        }
        if levels.len() < 2 {
            return Ok(None);
        }
        let inner = [first.tail(rest, first.n)];
        let saved = std::mem::replace(&mut self.in_list, true);
        let extra = levels.len().saturating_sub(1);
        // An unclosed div of the item closes at the line after it, as in
        // `list`.
        let end_line = self.end_line;
        let cut_line = self.cut_line.take();
        self.end_line = next.map(|l| l.n).or(cut_line).unwrap_or(end_line);
        self.depth += extra;
        let blocks = self.blocks(&inner);
        self.depth -= extra;
        self.in_list = saved;
        self.end_line = end_line;
        self.cut_line = cut_line;
        let mut blocks = blocks?;
        for (kind, attrs) in levels.into_iter().rev() {
            blocks = vec![match kind {
                ListKind::Bullet => Block::BulletList(vec![blocks]),
                ListKind::Ordered(..) => Block::ordered_list(attrs, vec![blocks]),
            }];
        }
        out.extend(blocks);
        Ok(Some(1))
    }

    /// Turns a task box at the start of the first paragraph of an item
    /// into a symbol. The item is parsed first, so the text after the box
    /// stays text of the paragraph.
    fn task_box(&mut self, blocks: &mut [Block]) {
        if !self.ext(Extension::TaskLists) {
            return;
        }
        let Some(Block::Plain(xs) | Block::Para(xs)) = blocks.first_mut() else {
            return;
        };
        let [Inline::RawInline(b)] = xs.as_slice() else {
            return;
        };
        let Some(idx) = placeholder_index(&b.0, &b.1) else {
            return;
        };
        let Some(pending) = self.pending_inlines.get_mut(idx) else {
            return;
        };
        let text = pending.text.as_str();
        let symbol = match text.get(..3) {
            Some("[ ]") => "\u{2610}",
            Some("[x]" | "[X]") => "\u{2612}",
            _ => return,
        };
        let rest = text.get(3..).unwrap_or("");
        if !rest.is_empty() && !rest.starts_with(' ') {
            return;
        }
        let (first_line, more) = rest.split_once('\n').unwrap_or((rest, ""));
        if blank(first_line) && !more.is_empty() {
            return;
        }
        let rest = rest.trim_start_matches(SPACE);
        let rest_empty = rest.is_empty();
        let delta = text.len() - rest.len();
        if !rest_empty {
            match &mut pending.text {
                PendingText::Shared(_, start, _) => *start += delta,
                PendingText::Owned(s) => *s = text_from(s.get(delta..).unwrap_or("")),
            }
            pending.skip_plain = false;
        }
        let mut inlines = vec![Inline::Str(text_from(symbol))];
        if !rest_empty {
            inlines.push(Inline::Space);
            inlines.push(Inline::raw_inline(
                Format::new(PLACEHOLDER),
                encode_placeholder_index(idx),
            ));
        }
        *xs = inlines;
    }

    pub fn def_marker<'a>(&self, s: &'a str) -> Option<Cow<'a, str>> {
        let ind = indent(s);
        if ind > 3 {
            return None;
        }
        let t = s.get(ind..)?;
        let rest = t.strip_prefix(':').or_else(|| t.strip_prefix('~'))?;
        if !(rest.is_empty() || rest.starts_with(' ')) {
            return None;
        }
        let spaces = indent(rest);
        let text = rest.get(spaces..)?;
        if spaces >= 5 && !text.is_empty() {
            return Some(Cow::Owned(weavon_ast::join_text!(
                " ".repeat(spaces - 1),
                text
            )));
        }
        Some(Cow::Borrowed(text))
    }
}

pub fn compactify(items: &mut [Vec<Block>]) {
    let Some((last, others)) = items.split_last_mut() else {
        return;
    };
    let others_plain = others
        .iter()
        .all(|item| !item.iter().any(|b| matches!(b, Block::Para(_))));
    if !others_plain {
        return;
    }
    let paras = last.iter().filter(|b| matches!(b, Block::Para(_))).count();
    if paras == 1
        && let Some(Block::Para(xs)) = last.last_mut()
    {
        let xs = std::mem::take(xs);
        last.pop();
        last.push(Block::Plain(xs));
    }
}

/// Tells whether an item of kind `a` continues a list of kind `b`: `#.`
/// and a decimal number with a period mix in one list.
pub fn same_list(a: ListKind, b: ListKind) -> bool {
    let hash = ListKind::Ordered(ListNumberStyle::DefaultStyle, ListNumberDelim::DefaultDelim);
    let decimal = ListKind::Ordered(ListNumberStyle::Decimal, ListNumberDelim::Period);
    // A `#.` item continues a decimal or lowercase list with periods.
    a == b
        || (a == hash
            && matches!(
                b,
                ListKind::Ordered(
                    ListNumberStyle::Decimal
                        | ListNumberStyle::LowerAlpha
                        | ListNumberStyle::LowerRoman,
                    ListNumberDelim::Period
                )
            ))
        || (a == decimal && b == hash)
        || matches!((a, b),
            (ListKind::Ordered(ListNumberStyle::DefaultStyle, a_delim),
             ListKind::Ordered(_, b_delim)) if a_delim == b_delim)
}

/// The styles that an ordered list marker can have, in order of choice,
/// without an allocation.
#[derive(Default)]
struct Candidates {
    items: [Option<(ListNumberStyle, i64, Option<Text>)>; 2],
    len: usize,
}

impl Candidates {
    fn push(&mut self, item: (ListNumberStyle, i64, Option<Text>)) {
        if let Some(slot) = self.items.get_mut(self.len) {
            *slot = Some(item);
            self.len += 1;
        }
    }

    fn reverse(&mut self) {
        if let Some(items) = self.items.get_mut(..self.len) {
            items.reverse();
        }
    }

    fn into_items(self) -> impl Iterator<Item = (ListNumberStyle, i64, Option<Text>)> {
        self.items.into_iter().flatten()
    }
}
