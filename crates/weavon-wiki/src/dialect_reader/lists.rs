use crate::CrateResult as Result;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::{Block, Inline, ListAttributes, ListNumberStyle};

use super::{Dialect, Lines, Parser, indent, pipe_line};
use crate::depth_error;
use crate::dialect_inline::class;

impl Parser {
    pub(super) fn marker<'a>(&self, line: &'a str) -> Option<Marker<'a>> {
        let text = line.trim_start_matches([' ', '\t']);
        let indentation = indent(line);
        let mut kind = None;
        let (level, rest) = match self.dialect {
            Dialect::Tiki => {
                let first = *line.as_bytes().first()?;
                if !matches!(first, b'*' | b'#') {
                    return None;
                }
                let depth = line.bytes().take_while(|&b| b == first).count();
                if first == b'#' {
                    kind = Some(ListNumberStyle::DefaultStyle);
                }
                (depth, weavon_core::shared::str_from(line, depth))
            }
            Dialect::TWiki => {
                if indentation < 3 || !indentation.is_multiple_of(3) {
                    return None;
                }
                if let Some(rest) = text.strip_prefix('*') {
                    (
                        indentation,
                        rest.strip_prefix([' ', '\t'])
                            .or_else(|| rest.is_empty().then_some(rest))?,
                    )
                } else {
                    let (prefix, rest) = text.split_once(". ")?;
                    kind = Some(weavon_ast::match_name! { prefix,
                        "1" => ListNumberStyle::DefaultStyle,
                        "a" => ListNumberStyle::LowerAlpha,
                        "A" => ListNumberStyle::UpperAlpha,
                        "i" => ListNumberStyle::LowerRoman,
                        "I" => ListNumberStyle::UpperRoman,
                        _ => return None,
                    });
                    (indentation, rest)
                }
            }
            Dialect::Vim => {
                let (prefix, rest) = text.split_once(char::is_whitespace)?;
                weavon_ast::match_name! { prefix,
                    "*" | "-" => {},
                    "#" => kind = Some(ListNumberStyle::DefaultStyle),
                    _ => {
                        if !vim_ordered_marker(prefix) {
                            return None;
                        }
                        kind = Some(ListNumberStyle::DefaultStyle);
                    }
                }
                (indentation, rest)
            }
        };
        Some(Marker {
            level,
            kind,
            text: rest.trim(),
        })
    }

    pub(super) fn list(
        &mut self,
        source: &mut Lines<'_>,
        at: &mut usize,
        depth: usize,
    ) -> Result<Block> {
        let Some(first) = self.marker(source.line(*at)) else {
            return Ok(Block::BulletList(Vec::new()));
        };
        let mut frames: Vec<ListFrame> = Vec::new();
        let mut limit = first.level;
        let mut vim_root = first.level;
        while *at < source.lines.len() {
            let line = source.line(*at);
            if let Some(mark) = self.marker(line) {
                if mark.level < vim_root {
                    break;
                }
                let mut outdented = false;
                while frames.len() > 1
                    && frames.last().is_some_and(|frame| frame.level > mark.level)
                {
                    close_list(&mut frames);
                    outdented = true;
                }
                let vim_sibling = self.dialect == Dialect::Vim && outdented;
                if vim_sibling && frames.len() == 1 {
                    vim_root = mark.level;
                }
                let sibling = frames
                    .last()
                    .is_some_and(|frame| mark.level <= frame.level || vim_sibling);
                let new_kind = self.dialect != Dialect::Vim
                    && frames.last().is_some_and(|frame| frame.kind != mark.kind);
                if sibling && new_kind {
                    let item_depth = depth + frames.len();
                    if self.dialect == Dialect::TWiki
                        && let Some(item) =
                            frames.last_mut().and_then(|frame| frame.items.last_mut())
                    {
                        let items = self.inlines(line, item_depth, false)?;
                        append_item(item, items, self.dialect);
                        *at += 1;
                        continue;
                    }
                    if frames.len() == 1 {
                        break;
                    }
                    close_list(&mut frames);
                }
                if !sibling || new_kind {
                    if frames.len() >= self.depth.saturating_sub(depth) {
                        return Err(crate::BoxError::from(depth_error()));
                    }
                    frames.push(ListFrame {
                        level: mark.level,
                        kind: mark.kind,
                        items: Vec::new(),
                    });
                }
                limit = frames.last().map_or(mark.level, |frame| frame.level);
                let mut text = mark.text;
                let mut status = None;
                if self.dialect == Dialect::Vim {
                    (status, text) = todo(text);
                }
                let mut content = self.inlines(text, depth + frames.len(), false)?;
                if let Some(status) = status {
                    content.insert(0, status);
                }
                if let Some(frame) = frames.last_mut() {
                    frame.items.push(if content.is_empty() {
                        Vec::new()
                    } else {
                        vec![Block::Plain(content)]
                    });
                }
                *at += 1;
                continue;
            }
            let item_depth = depth + frames.len();
            let Some(frame) = frames.last_mut() else {
                break;
            };
            let Some(item) = frame.items.last_mut() else {
                break;
            };
            if line.trim().is_empty() {
                break;
            }
            if self.dialect == Dialect::Vim && self.comment(line) {
                *at += 1;
                continue;
            }
            if self.dialect == Dialect::TWiki
                && indent(line) > limit
                && self.definition(line).is_some()
            {
                item.push(self.definitions(source, at, item_depth)?);
                continue;
            }
            if self.dialect == Dialect::Vim
                && ((line.trim_start().starts_with("{{{") || line.trim_start().starts_with("{{$"))
                    || pipe_line(line))
                && let Some(block) = self.special(source, at, item_depth)?
            {
                item.push(block);
                continue;
            }
            let continuation = match self.dialect {
                Dialect::Tiki => line.strip_prefix('+'),
                Dialect::TWiki => (indent(line) > limit
                    || indent(line) == limit && self.definition(line).is_some())
                .then_some(line),
                Dialect::Vim => (indent(line) > first.level).then_some(line),
            };
            let Some(text) = continuation else { break };
            let items = self.inlines(text, item_depth, false)?;
            append_item(item, items, self.dialect);
            *at += 1;
        }
        while frames.len() > 1 {
            close_list(&mut frames);
        }
        Ok(frames
            .pop()
            .map_or(Block::BulletList(Vec::new()), ListFrame::block))
    }

    pub(super) fn definition<'a>(&self, line: &'a str) -> Option<(&'a str, &'a str)> {
        match self.dialect {
            Dialect::Tiki => line.strip_prefix(';')?.split_once(':'),
            Dialect::TWiki if indent(line) >= 3 => {
                line.trim_start().strip_prefix("$ ")?.split_once(':')
            }
            Dialect::TWiki => None,
            Dialect::Vim if indent(line) < 4 => {
                let line = line.trim_end();
                for (at, _) in line.rmatch_indices("::") {
                    let end = at + 2;
                    if end == line.len()
                        || weavon_core::shared::str_from(line, end).starts_with(char::is_whitespace)
                    {
                        if weavon_core::shared::str_to(line, at).ends_with(':')
                            && line.as_bytes().get(at + 2) == Some(&b':')
                        {
                            continue;
                        }
                        return Some((
                            weavon_core::shared::str_to(line, at),
                            weavon_core::shared::str_from(line, end),
                        ));
                    }
                }
                None
            }
            Dialect::Vim => None,
        }
    }

    pub(super) fn definitions(
        &mut self,
        source: &Lines<'_>,
        at: &mut usize,
        depth: usize,
    ) -> Result<Block> {
        let mut out: Vec<(Vec<Inline>, Vec<Vec<Block>>)> = Vec::new();
        while let Some((term, value)) = self.definition(source.line(*at)) {
            let line = source.line(*at);
            let indentation = indent(line);
            let mut items = self.inlines(value, depth, false)?;
            *at += 1;
            if self.dialect != Dialect::Vim {
                loop {
                    let next = source.line(*at);
                    let tail = if self.dialect == Dialect::Tiki {
                        next.strip_prefix('+')
                    } else {
                        (indent(next) > indentation
                            && !next.trim().is_empty()
                            && self.definition(next).is_none()
                            && self.marker(next).is_none())
                        .then_some(next)
                    };
                    let Some(tail) = tail else { break };
                    items.push(Inline::Space);
                    items.extend(self.inlines(tail, depth, false)?);
                    *at += 1;
                }
            }
            let blocks = if items.is_empty() {
                Vec::new()
            } else {
                vec![Block::Plain(items)]
            };
            if self.dialect == Dialect::Vim && term.trim().is_empty() {
                if let Some((_, values)) = out.last_mut() {
                    if !blocks.is_empty() {
                        values.push(blocks);
                    }
                } else {
                    out.push((Vec::new(), vec![blocks]));
                }
            } else {
                out.push((self.inlines(term, depth, false)?, vec![blocks]));
            }
        }
        for (_, definitions) in &mut out {
            if definitions.len() > 1 && definitions.first().is_some_and(Vec::is_empty) {
                definitions.remove_at(0);
            }
        }
        Ok(Block::DefinitionList(out))
    }
}

fn vim_ordered_marker(text: &str) -> bool {
    let Some(marker) = text.strip_suffix(['.', ')']).filter(|s| !s.is_empty()) else {
        return false;
    };
    marker.bytes().all(|b| b.is_ascii_digit())
        || text.ends_with(')')
            && (marker.len() == 1 && marker.bytes().all(|b| b.is_ascii_alphabetic())
                || marker.bytes().all(|b| b"ivxlcdm".contains(&b))
                || marker.bytes().all(|b| b"IVXLCDM".contains(&b)))
}

pub(super) struct Marker<'a> {
    level: usize,
    kind: Option<ListNumberStyle>,
    text: &'a str,
}

struct ListFrame {
    level: usize,
    kind: Option<ListNumberStyle>,
    items: Vec<Vec<Block>>,
}

impl ListFrame {
    fn block(self) -> Block {
        if let Some(style) = self.kind {
            Block::ordered_list(
                ListAttributes {
                    style,
                    ..ListAttributes::default()
                },
                self.items,
            )
        } else {
            Block::BulletList(self.items)
        }
    }
}

fn close_list(frames: &mut Vec<ListFrame>) {
    if let Some(frame) = frames.pop()
        && let Some(item) = frames.last_mut().and_then(|parent| parent.items.last_mut())
    {
        item.push(frame.block());
    }
}

fn append_item(item: &mut Vec<Block>, items: Vec<Inline>, dialect: Dialect) {
    if let Some(Block::Plain(last)) = item.last_mut() {
        if !matches!(last.last(), Some(Inline::LineBreak)) {
            last.push(if dialect == Dialect::Vim {
                Inline::SoftBreak
            } else {
                Inline::Space
            });
        }
        last.extend(items);
    } else {
        item.push(Block::Plain(items));
    }
}

fn todo(text: &str) -> (Option<Inline>, &str) {
    for (marker, class_name) in [
        ("[ ]", "done0"),
        ("[.]", "done1"),
        ("[o]", "done2"),
        ("[O]", "done3"),
        ("[X]", "done4"),
        ("[-]", "rejected"),
    ] {
        if let Some(rest) = text.strip_prefix(marker)
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            return (
                Some(Inline::span(class(class_name), Vec::new())),
                rest.trim_start(),
            );
        }
    }
    (None, text)
}
