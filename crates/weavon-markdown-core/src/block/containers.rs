use super::*;
use weavon_core::shared::IntoText;

pub fn div_fence(t: &str) -> Option<(usize, &str)> {
    let n = t.len() - t.trim_start_matches(':').len();
    if n < 3 {
        return None;
    }
    Some((n, t.get(n..)?.trim_matches(SPACE)))
}

/// Returns the index of the fence that closes the div whose opening fence
/// is `lines[0]`. One pass with a stack of open fences gives `found` the
/// closer of each opener in it, or `None` for one with no closer. With
/// `raw_html`, a fence line inside a comment or a processing instruction
/// over lines does not count. An opening fence right after a line of a
/// paragraph is text of the paragraph.
pub fn container_content(t: &str) -> &str {
    let mut s = t;
    loop {
        let u = s.trim_start_matches(' ');
        if let Some(r) = u.strip_prefix('>') {
            s = r.strip_prefix(' ').unwrap_or(r);
            continue;
        }
        let digits = u.len() - u.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let marker = if digits > 0 {
            u.get(digits..)
                .and_then(|r| r.strip_prefix('.').or_else(|| r.strip_prefix(')')))
        } else {
            u.strip_prefix(['-', '*', '+'])
        };
        match marker.and_then(|r| r.strip_prefix(' ')) {
            Some(r) => s = r,
            None => return s,
        }
    }
}

pub fn closes_fence(t: &str, c: char, n: usize) -> bool {
    let tt = container_content(t).trim_matches(SPACE);
    tt.len() - tt.trim_start_matches(c).len() >= n && tt.trim_start_matches(c).is_empty()
}

impl Parser {
    pub fn block_quote(&mut self, lines: &[Ln], out: &mut Vec<Block>) -> Result<Option<usize>> {
        fn quote_start(s: &str) -> Option<&str> {
            if indent(s) > 3 {
                return None;
            }
            let t = s.trim_start_matches(SPACE).strip_prefix('>')?;
            Some(t.strip_prefix(' ').unwrap_or(t))
        }
        let Some(first) = lines.first() else {
            return Ok(None);
        };
        let Some(text) = quote_start(first.t()) else {
            return Ok(None);
        };
        let single_line = lines.get(1).is_none_or(|l| l.is_blank());
        if single_line && !self.ext(Extension::Alerts) && quote_start(text).is_some() {
            // Nested markers on one line: strip them all at once, so that
            // the line is not copied again for each level.
            let mut levels = 0usize;
            let mut rest = first.t();
            let budget = self.max_depth.saturating_sub(self.depth).max(1);
            while levels < budget
                && indent(rest) <= 3
                && let Some(after) = rest.trim_start_matches(SPACE).strip_prefix('>')
            {
                rest = after.strip_prefix(' ').unwrap_or(after);
                levels += 1;
            }
            let inner = [first.tail(rest, first.n), Ln::new("", 0)];
            // Each stripped level counts toward the nesting limit.
            self.depth += levels.saturating_sub(1);
            let blocks = self.quote_blocks(&inner, first.n);
            self.depth -= levels.saturating_sub(1);
            let mut blocks = blocks?;
            for _ in 0..levels {
                blocks = vec![Block::BlockQuote(blocks)];
            }
            out.extend(blocks);
            return Ok(Some(1));
        }
        let mut inner = self.take_ln_buf();
        inner.push(first.tail(text, first.n));
        // A fence check needs the memo only rarely, so it starts empty.
        let mut fences: Option<FenceMemo> = None;
        let mut j = 1;
        while let Some(line) = lines.get(j) {
            crate::step(1);
            if line.is_blank() {
                break;
            }
            match quote_start(line.t()) {
                Some(text) => inner.push(line.tail(text, line.n)),
                None if self.ends_lazy_quote(line.t()) => break,
                None if self.in_list && self.def_marker(line.t()).is_some() => break,
                // In a list item, a list marker ends the quote as it ends a
                // paragraph of the item.
                None if self.in_list
                    && indent(line.t()) <= 3
                    && !is_hrule(line.t())
                    && (self.marker(line.t(), None).is_some() || self.foreign_marker(line.t())) =>
                {
                    break;
                }
                // A backtick fence ends a paragraph, so it ends the quote.
                None if line.t().starts_with('`')
                    && self
                        .fenced_code(
                            lines.get(j..).unwrap_or(&[]),
                            j,
                            fences.get_or_insert_with(FenceMemo::default),
                            &mut Vec::new(),
                        )
                        .is_some() =>
                {
                    break;
                }
                None if !self.ext(Extension::BlankBeforeHeader)
                    && line.indent() <= 3
                    && self.atx(line.t().trim_start_matches(SPACE)).is_some() =>
                {
                    inner.push(line.dedent(line.indent()));
                }
                None if j == 1 && blank(text) => inner.push(line.dedent(line.indent())),
                None => inner.push(line.clone()),
            }
            j += 1;
        }
        let trailing_empty = lines
            .get(j - 1)
            .map_or_else(|| Ln::new("", 0), |l| l.as_empty_with_n(0));
        inner.push(trailing_empty);
        let callout = self.callout_header(inner.first());
        let alert = if callout.is_some() {
            None
        } else if self.ext(Extension::Alerts) {
            inner
                .first()
                .and_then(|l| alert_kind(l.t().trim_matches(SPACE)))
        } else {
            None
        };
        let slice_start = usize::from(alert.is_some() || callout.is_some());
        let last = lines.get(j - 1).map_or(0, |l| l.n);
        let blocks = self.quote_blocks(inner.get(slice_start..).unwrap_or(&[]), last);
        self.put_ln_buf(inner);
        let blocks = blocks?;
        if let Some(mut callout) = callout {
            callout.body = blocks;
            out.push(callout.into_block());
            return Ok(Some(j));
        }
        match alert {
            Some((class, title)) => {
                let mut content = vec![Block::div(
                    Attr::new("", vec!["title".into()], vec![]),
                    vec![Block::Para(vec![Inline::Str(title.into_text())])],
                )];
                content.extend(blocks);
                out.push(Block::div(
                    Attr::new("", vec![class.into_text(), "alert".into()], vec![]),
                    content,
                ));
            }
            None => out.push(Block::BlockQuote(blocks)),
        }
        Ok(Some(j))
    }

    /// Reads the first line of a block quote as a callout header when
    /// `x_callouts` or `x_alerts` is on.
    fn callout_header(&self, first: Option<&Ln>) -> Option<weavon_ast::callout::Callout> {
        let obsidian = self.ext(Extension::XCallouts);
        if !obsidian && !self.ext(Extension::XAlerts) {
            return None;
        }
        (self.cold.callout_header)(first?.t(), obsidian)
    }

    /// Parses the lines of a block quote whose last line is `last`. Oracle
    /// probes: an unclosed div in it closes 2 lines after that line, also
    /// before a closing tag that cuts the lines (oracle: `<div>`, `> - <div>`,
    /// `</div>` reports line 4).
    pub fn quote_blocks(&mut self, inner: &[Ln], last: u32) -> Result<Vec<Block>> {
        let end_line = self.end_line;
        let cut_line = self.cut_line.take();
        if last != 0 {
            self.end_line = last.saturating_add(2);
        }
        let blocks = self.blocks(inner);
        self.end_line = end_line;
        self.cut_line = cut_line;
        blocks
    }
}

fn alert_kind(s: &str) -> Option<(&'static str, &'static str)> {
    weavon_ast::match_name! { s,
        "[!NOTE]" => Some(("note", "Note")),
        "[!TIP]" => Some(("tip", "Tip")),
        "[!IMPORTANT]" => Some(("important", "Important")),
        "[!WARNING]" => Some(("warning", "Warning")),
        "[!CAUTION]" => Some(("caution", "Caution")),
        _ => None,
    }
}
