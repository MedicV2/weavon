use crate::CrateResult as Result;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::{Attr, Block, Inline, ListAttributes, ListNumberDelim, ListNumberStyle};

use super::{
    State, close_quote, collect_delimited, expand_tabs, joined, paragraph_ends, t2t_comment,
    trim_line, trim_line_start,
};
use crate::{Format, check_depth};

impl State<'_> {
    pub(super) fn haddock_code(&mut self, line: &str, depth: usize) -> Result<Vec<Inline>> {
        let xs = self.inline.parse(line, depth + 1)?;
        let mut out = Vec::new();
        let mut text = weavon_ast::Text::default();
        for x in xs {
            match x {
                Inline::Str(s) => text.push_str(&s),
                Inline::Space => text.push(' '),
                Inline::Emph(xs) => {
                    out.push(Inline::code(Attr::default(), std::mem::take(&mut text)));
                    out.push(Inline::Emph(vec![Inline::code(
                        Attr::default(),
                        weavon_core::shared::stringify(&xs),
                    )]));
                }
                other => {
                    if !text.is_empty() {
                        out.push(Inline::code(Attr::default(), std::mem::take(&mut text)));
                    }
                    out.push(other);
                }
            }
        }
        out.push(Inline::code(Attr::default(), text));
        Ok(out)
    }

    pub(super) fn t2t_quote(
        &mut self,
        lines: &[&str],
        start: usize,
        depth: usize,
    ) -> Result<(usize, Block)> {
        let mut frames: Vec<Vec<Block>> = vec![Vec::new()];
        let mut i = start;
        while let Some(line) = lines.get(i).filter(|s| s.starts_with('\t')) {
            let tabs = line.bytes().take_while(|&c| c == b'\t').count();
            if line.trim().is_empty() {
                i += 1;
                continue;
            }
            check_depth(depth.saturating_add(tabs), self.inline.limit)?;
            while frames.len() > tabs {
                close_quote(&mut frames);
            }
            frames.resize_with(tabs, Vec::new);
            let begin = i;
            i += 1;
            while let Some(next) = lines.get(i).filter(|s| !s.trim().is_empty()) {
                if next.bytes().take_while(|&c| c == b'\t').count() != tabs {
                    break;
                }
                i += 1;
            }
            let text = lines
                .get(begin..i)
                .unwrap_or_default()
                .iter()
                .map(|s| s.trim())
                .collect::<Vec<_>>()
                .join("\n");
            if let Some(frame) = frames.last_mut() {
                frame.push(Block::Para(self.inline.parse(&text, depth + tabs)?));
            }
        }
        while frames.len() > 1 {
            close_quote(&mut frames);
        }
        Ok((i, Block::BlockQuote(frames.pop().unwrap_or_default())))
    }

    pub(super) fn definitions(
        &mut self,
        lines: &[&str],
        start: usize,
        depth: usize,
    ) -> Result<(usize, Block)> {
        let format = self.inline.format;
        let mut i = start;
        let mut items = Vec::new();
        while let Some((term, definition)) =
            lines.get(i).and_then(|line| self::definition(format, line))
        {
            let xs = self.inline.parse(trim_line(format, term), depth + 1)?;
            i += 1;
            let begin = i;
            let margin = if format == Format::T2t {
                lines[i - 1].len() - lines[i - 1].trim_start_matches(' ').len() + 2
            } else {
                1
            };
            while i < lines.len()
                && (lines[i].len() - lines[i].trim_start_matches(' ').len() >= margin
                    && !trim_line(format, lines[i]).is_empty()
                    && self::definition(format, lines[i]).is_none()
                    || format == Format::Textile
                        && definition.trim().is_empty()
                        && self::definition(format, lines[i]).is_none())
            {
                let close = lines[i].trim_end().ends_with("=:");
                i += 1;
                if close {
                    break;
                }
            }
            let mut text = if format == Format::T2t {
                lines
                    .get(begin..i)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|line| line.get(margin..))
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                joined(
                    trim_line(format, definition),
                    lines.get(begin..i).unwrap_or_default(),
                )
            };
            if definition.trim().is_empty() && format == Format::Textile && text.ends_with("=:") {
                text.truncate_at(text.len() - 2);
            }
            let blocks = match format {
                Format::Textile if !definition.trim().is_empty() => {
                    vec![Block::Plain(self.inline.parse(&text, depth + 1)?)]
                }
                Format::Haddock => vec![Block::Para(self.inline.parse(&text, depth + 1)?)],
                Format::Muse => self.muse_definition_body(&text, depth + 1)?,
                _ => {
                    let mut blocks = self.blocks(&text.lines().collect::<Vec<_>>(), depth + 1)?;
                    if format == Format::T2t
                        && let [Block::Para(xs)] = blocks.as_mut_slice()
                    {
                        blocks[0] = Block::Plain(std::mem::take(xs));
                    }
                    blocks
                }
            };
            items.push((xs, vec![blocks]));
            if matches!(format, Format::Haddock | Format::Muse)
                && lines.get(i).is_some_and(|s| s.trim().is_empty())
                && lines
                    .get(i + 1)
                    .and_then(|s| self::definition(format, s))
                    .is_some()
            {
                i += 1;
            }
        }
        Ok((i, Block::DefinitionList(items)))
    }

    fn muse_definition_body(&mut self, text: &str, mut depth: usize) -> Result<Vec<Block>> {
        let mut lines = text.lines().collect::<Vec<_>>();
        let mut terms = Vec::new();
        while let Some((term, body)) = lines
            .first()
            .and_then(|line| definition(Format::Muse, line))
        {
            terms.push(
                self.inline
                    .parse(trim_line(Format::Muse, term), depth + 1)?,
            );
            lines[0] = trim_line(Format::Muse, body);
            depth += 1;
        }
        let mut blocks = self.blocks(&lines, depth)?;
        for term in terms.into_iter().rev() {
            blocks = vec![Block::DefinitionList(vec![(term, vec![blocks])])];
        }
        Ok(blocks)
    }

    pub(super) fn lists(
        &mut self,
        lines: &[&str],
        start: usize,
        depth: usize,
    ) -> Result<(usize, Vec<Block>)> {
        let mut frames: Vec<ListFrame> = Vec::new();
        let mut out = Vec::new();
        let mut i = start;
        let format = self.inline.format;
        while let Some(&line) = lines.get(i) {
            if let Some(mut marker) = list_marker(format, line) {
                while let Some(frame) = frames.last().filter(|frame| frame.indent >= marker.indent)
                {
                    if format == Format::T2t && frame.ordered == marker.ordered {
                        if frames.len() == 1 {
                            frames[0].indent = marker.indent;
                            break;
                        }
                        if frames[frames.len() - 2].indent < marker.indent {
                            marker.indent = frame.indent;
                            break;
                        }
                    }
                    if frame.indent == marker.indent
                        && frame.ordered == marker.ordered
                        && frame.style == marker.style
                    {
                        break;
                    }
                    self.close_list(&mut frames, &mut out, depth)?;
                }
                if format == Format::T2t
                    && let Some(frame) = frames.last_mut()
                    && frame.ordered == marker.ordered
                    && marker.indent == frame.indent + 1
                {
                    frame.indent = marker.indent;
                }
                if frames
                    .last()
                    .is_some_and(|frame| frame.indent < marker.indent)
                {
                    self.finish_item(&mut frames, depth)?;
                }
                if frames
                    .last()
                    .is_none_or(|frame| frame.indent < marker.indent)
                {
                    frames.push(ListFrame {
                        indent: marker.indent,
                        ordered: marker.ordered,
                        start: marker.start,
                        style: marker.style,
                        items: Vec::new(),
                        current: Vec::new(),
                        text: Vec::new(),
                        loose: false,
                    });
                    check_depth(depth.saturating_add(frames.len()), self.inline.limit)?;
                } else {
                    self.finish_item(&mut frames, depth)?;
                    if let Some(frame) = frames.last_mut() {
                        frame.items.push(std::mem::take(&mut frame.current));
                    }
                }
                let item_depth = depth + frames.len();
                if let Some(frame) = frames.last_mut() {
                    if format == Format::T2t
                        && let Some(block) = self.t2t_inline_list(marker.body, item_depth)?
                    {
                        frame.current.push(block);
                    } else {
                        frame.text.push(marker.body);
                    }
                }
            } else if line.trim().is_empty() {
                let next = lines.get(i + 1);
                if matches!(format, Format::Muse | Format::T2t)
                    && next.is_some_and(|next| {
                        let indent = next.len() - next.trim_start_matches(' ').len();
                        !next.trim().is_empty()
                            && frames.last().is_some_and(|frame| indent > frame.indent)
                            && list_marker(format, next).is_none()
                    })
                {
                    self.finish_item(&mut frames, depth)?;
                    if let Some(frame) = frames.last_mut() {
                        frame.loose = true;
                    }
                } else if format == Format::Textile
                    || next.is_none_or(|s| s.trim().is_empty() || list_marker(format, s).is_none())
                {
                    break;
                } else if format == Format::T2t
                    && let Some(frame) = frames.last_mut()
                    && next
                        .and_then(|line| list_marker(format, line))
                        .is_some_and(|marker| marker.indent >= frame.indent)
                {
                    frame.loose = true;
                }
            } else if format == Format::T2t && weavon_ast::is_name!(line.trim(), "-" | "+" | ":") {
                let indent = line.len() - line.trim_start_matches(' ').len();
                if frames.len() == 1 && frames.last().is_some_and(|frame| frame.indent == indent) {
                    break;
                }
                if frames.len() > 1 && frames.last().is_some_and(|frame| frame.indent == indent) {
                    self.close_list(&mut frames, &mut out, depth)?;
                }
                if let Some(frame) = frames.last_mut() {
                    frame.text.push(line.trim());
                }
            } else if format == Format::Textile
                && let Some(first) = line.strip_prefix("<pre>")
            {
                let (code, end) = collect_delimited(lines, i, first, "</pre>");
                let Some(end) = end else { break };
                self.finish_item(&mut frames, depth)?;
                if let Some(frame) = frames.last_mut() {
                    frame.current.push(Block::code_block(
                        Attr::default(),
                        weavon_core::shared::text_owned(expand_tabs(
                            code.trim_matches('\n'),
                            self.inline.options.tab_stop,
                        )),
                    ));
                }
                i = end;
                continue;
            } else if paragraph_ends(format, line) || format == Format::T2t && t2t_comment(line) {
                break;
            } else {
                if format == Format::T2t {
                    let indent = line.len() - line.trim_start_matches(' ').len();
                    while frames.len() > 1
                        && frames.last().is_some_and(|frame| frame.indent >= indent)
                    {
                        self.close_list(&mut frames, &mut out, depth)?;
                    }
                }
                if let Some(frame) = frames.last_mut() {
                    frame.text.push(trim_line(format, line));
                }
            }
            i += 1;
        }
        while !frames.is_empty() {
            self.close_list(&mut frames, &mut out, depth)?;
        }
        Ok((i, out))
    }

    fn t2t_inline_list(&mut self, mut text: &str, depth: usize) -> Result<Option<Block>> {
        let mut lists = Vec::new();
        while let Some(marker) = list_marker(Format::T2t, text) {
            lists.push(marker.ordered);
            check_depth(depth + lists.len(), self.inline.limit)?;
            text = marker.body;
        }
        let mut item = if let Some((term, _)) = definition(Format::T2t, text) {
            vec![Block::DefinitionList(vec![(
                self.inline.parse(term, depth + lists.len() + 1)?,
                vec![vec![]],
            )])]
        } else if lists.is_empty() {
            return Ok(None);
        } else {
            vec![Block::Plain(self.inline.parse(text, depth + lists.len())?)]
        };
        for ordered in lists.into_iter().rev() {
            item = vec![if ordered {
                Block::ordered_list(ListAttributes::default(), vec![item])
            } else {
                Block::BulletList(vec![item])
            }];
        }
        Ok(item.pop())
    }

    fn finish_item(&mut self, frames: &mut [ListFrame<'_>], depth: usize) -> Result<()> {
        let level = depth + frames.len();
        if let Some(frame) = frames.last_mut()
            && !frame.text.is_empty()
        {
            let mut xs = self.inline.parse(&frame.text.join("\n"), level)?;
            if self.inline.format == Format::Textile
                && frame.text.last().is_some_and(|text| text.ends_with(' '))
            {
                xs.push(Inline::Space);
            }
            frame.text.clear();
            frame.current.push(
                if matches!(self.inline.format, Format::Muse | Format::Haddock) {
                    Block::Para(xs)
                } else {
                    Block::Plain(xs)
                },
            );
        }
        Ok(())
    }

    fn close_list(
        &mut self,
        frames: &mut Vec<ListFrame<'_>>,
        out: &mut Vec<Block>,
        depth: usize,
    ) -> Result<()> {
        self.finish_item(frames, depth)?;
        if let Some(mut frame) = frames.pop() {
            frame.items.push(frame.current);
            if frame.loose {
                for block in frame.items.iter_mut().flatten() {
                    if let Block::Plain(xs) = block {
                        *block = Block::Para(std::mem::take(xs));
                    }
                }
            }
            let block = if frame.ordered {
                let mut attr = ListAttributes {
                    start: frame.start,
                    ..Default::default()
                };
                if self.inline.format == Format::Muse {
                    attr.style = frame.style;
                    attr.delim = ListNumberDelim::Period;
                }
                Block::ordered_list(attr, frame.items)
            } else {
                Block::BulletList(frame.items)
            };
            frames
                .last_mut()
                .map_or(out, |parent| &mut parent.current)
                .push(block);
        }
        Ok(())
    }
}

pub(super) struct ListMarker<'a> {
    indent: usize,
    ordered: bool,
    start: i64,
    style: ListNumberStyle,
    body: &'a str,
}
struct ListFrame<'a> {
    indent: usize,
    ordered: bool,
    start: i64,
    style: ListNumberStyle,
    items: Vec<Vec<Block>>,
    current: Vec<Block>,
    text: Vec<&'a str>,
    loose: bool,
}

pub(super) fn list_marker(format: Format, line: &str) -> Option<ListMarker<'_>> {
    let trim = line.trim_start_matches(' ');
    let indent = line.len() - trim.len();
    let marker = trim.as_bytes().first().copied()?;
    if format == Format::Textile {
        if indent != 0 || !matches!(marker, b'*' | b'#') {
            return None;
        }
        let indent = trim.bytes().take_while(|&c| c == marker).count();
        let (start, tail) = if marker == b'#'
            && weavon_core::shared::str_from(trim, indent).starts_with(|c: char| c.is_ascii_digit())
        {
            let (start, tail) = weavon_core::shared::str_from(trim, indent).split_once(' ')?;
            (weavon_data::parse_i64(start)?, tail)
        } else {
            (
                1,
                weavon_core::shared::str_from(trim, indent).strip_prefix(" ")?,
            )
        };
        return Some(ListMarker {
            indent,
            ordered: marker == b'#',
            start,
            style: ListNumberStyle::DefaultStyle,
            body: tail.trim_start(),
        });
    }
    if format == Format::Muse && indent == 0 {
        return None;
    }
    if let Some(body) = match format {
        Format::T2t | Format::Muse => trim.strip_prefix("- "),
        Format::Haddock => trim.strip_prefix("* ").or_else(|| trim.strip_prefix("- ")),
        _ => None,
    } {
        if format == Format::T2t && body.starts_with(char::is_whitespace) {
            return None;
        }
        return Some(ListMarker {
            indent,
            ordered: false,
            start: 1,
            style: ListNumberStyle::DefaultStyle,
            body: trim_line_start(format, body),
        });
    }
    let (number, body) = if format == Format::T2t {
        ("1", trim.strip_prefix("+ ")?)
    } else if format == Format::Haddock && trim.starts_with('(') {
        weavon_core::shared::str_from(trim, 1).split_once(") ")?
    } else {
        trim.split_once(". ")?
    };
    let (start, style) = if format == Format::Muse {
        muse_list_number(number)?
    } else {
        (
            weavon_data::parse_i64(number)?,
            ListNumberStyle::DefaultStyle,
        )
    };
    Some(ListMarker {
        indent,
        ordered: true,
        start,
        style,
        body: trim_line_start(format, body),
    })
}

fn muse_list_number(text: &str) -> Option<(i64, ListNumberStyle)> {
    use ListNumberStyle::{Decimal, LowerAlpha, LowerRoman, UpperAlpha, UpperRoman};

    if let Some(value) = weavon_data::parse_i64(text) {
        return Some((value, Decimal));
    }
    let upper = text.starts_with(|ch: char| ch.is_ascii_uppercase());
    let lower = text.bytes().all(|byte| byte.is_ascii_lowercase());
    if !lower && !text.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return None;
    }
    let roman = [
        "m", "cm", "d", "cd", "c", "xc", "l", "xl", "x", "ix", "v", "iv", "i",
    ];
    let values = [1000, 900, 500, 400, 100, 90, 50, 40, 10, 9, 5, 4, 1];
    let lower_text = text.to_ascii_lowercase();
    let mut rest = lower_text.as_str();
    let mut value = 0i64;
    for (mark, amount) in roman.into_iter().zip(values) {
        while let Some(tail) = rest.strip_prefix(mark) {
            value = value.checked_add(amount)?;
            rest = tail;
        }
    }
    if value > 0 && rest.is_empty() {
        return Some((value, if upper { UpperRoman } else { LowerRoman }));
    }
    let [letter] = lower_text.as_bytes() else {
        return None;
    };
    Some((
        i64::from(letter - b'a' + 1),
        if upper { UpperAlpha } else { LowerAlpha },
    ))
}

pub(super) fn definition(format: Format, line: &str) -> Option<(&str, &str)> {
    match format {
        Format::Textile => line.strip_prefix("- ")?.split_once(" :="),
        Format::Muse => line.trim_start().split_once(" :: "),
        Format::Haddock => line.trim_start().strip_prefix('[')?.split_once("] "),
        Format::T2t => Some((line.trim_start().strip_prefix(": ")?, "")),
        _ => None,
    }
}
