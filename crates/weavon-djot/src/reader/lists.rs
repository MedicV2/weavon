use super::*;
use weavon_ast::slicing::EditExt as _;

#[derive(Clone, Copy)]
pub(super) struct Marker {
    kind: char,
    ordered: Option<ListAttributes>,
    pub(super) skip: usize,
    task: bool,
}

impl Marker {
    fn same_list(self, other: Self) -> bool {
        self.kind == other.kind
            && self.task == other.task
            && self.ordered.map(|m| (m.style, m.delim)) == other.ordered.map(|m| (m.style, m.delim))
    }
}

fn list_block(marker: Marker, items: Vec<Vec<Block>>) -> Block {
    if let Some(attr) = marker.ordered {
        Block::ordered_list(attr, items)
    } else {
        Block::BulletList(items)
    }
}

pub(super) fn list_marker(text: &str) -> Option<Marker> {
    let split = text.find([' ', '\t']).unwrap_or(text.len());
    let token = weavon_core::shared::str_to(text, split);
    let skip = if split < text.len() { split + 1 } else { split };
    let body = weavon_core::shared::str_from(text, skip);
    if let "-" | "+" | "*" | ":" = token {
        let task = token != ":"
            && ["[x]", "[X]", "[ ]"].iter().any(|mark| {
                body.strip_prefix(mark)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t']))
            });
        return Some(Marker {
            kind: token.as_bytes().first().copied().unwrap_or(0) as char,
            ordered: None,
            skip,
            task,
        });
    }
    let (value, delim) = if let Some(value) = token
        .strip_prefix('(')
        .and_then(|text| text.strip_suffix(')'))
    {
        (value, ListNumberDelim::TwoParens)
    } else if let Some(value) = token.strip_suffix(')') {
        (value, ListNumberDelim::OneParen)
    } else {
        (token.strip_suffix('.')?, ListNumberDelim::Period)
    };
    let (start, style) = if let Ok(number) = value.parse::<i64>() {
        (number, ListNumberStyle::Decimal)
    } else {
        let lower = value.bytes().all(|b| b.is_ascii_lowercase());
        if !lower && !value.bytes().all(|b| b.is_ascii_uppercase()) {
            return None;
        }
        if let Some(roman) = roman_value(value).filter(|_| {
            value.len() > 1 || weavon_ast::is_name!(value, "i" | "I" | "v" | "V" | "x" | "X")
        }) {
            (
                roman,
                if lower {
                    ListNumberStyle::LowerRoman
                } else {
                    ListNumberStyle::UpperRoman
                },
            )
        } else if value.len() == 1 && value.as_bytes()[0].is_ascii_alphabetic() {
            (
                (value.as_bytes()[0].to_ascii_lowercase() - b'a' + 1) as i64,
                if lower {
                    ListNumberStyle::LowerAlpha
                } else {
                    ListNumberStyle::UpperAlpha
                },
            )
        } else {
            return None;
        }
    };
    Some(Marker {
        kind: '1',
        ordered: Some(ListAttributes {
            start,
            style,
            delim,
        }),
        skip,
        task: false,
    })
}

fn roman_value(text: &str) -> Option<i64> {
    let mut total = 0;
    let mut previous = 0;
    for c in text.bytes().rev() {
        let value = match c.to_ascii_lowercase() {
            b'i' => 1,
            b'v' => 5,
            b'x' => 10,
            b'l' => 50,
            b'c' => 100,
            b'd' => 500,
            b'm' => 1000,
            _ => return None,
        };
        if value >= previous {
            total += value;
        } else {
            total -= value;
        }
        previous = value;
    }
    (total > 0).then_some(total)
}

impl<'s> State<'_, 's> {
    pub(super) fn list(
        &mut self,
        lines: &[Line<'s>],
        start: usize,
        marker: Marker,
        depth: usize,
    ) -> Result<(Block, usize)> {
        self.check_depth(depth + 1)?;
        let mut cursor = start;
        let mut items = Vec::new();
        let mut definitions = Vec::new();
        let mut loose = false;
        let base_column = lines.get(start).map_or(0, |l| l.trim().column);
        while let Some(line) = lines.get(cursor).copied() {
            let line = line.trim();
            let Some(current) = list_marker(line.text)
                .filter(|m| line.column == base_column && m.same_list(marker))
            else {
                break;
            };
            let first = line.tail(current.skip);
            cursor += 1;
            let mut body = vec![first];
            let mut blank = false;
            let mut has_definition = false;
            while let Some(next) = lines.get(cursor).copied() {
                let trimmed = next.trim();
                if trimmed.text.is_empty() {
                    blank = true;
                    body.push(next);
                } else if trimmed.column > base_column {
                    if blank && marker.kind == ':' && has_definition {
                        loose = true;
                    }
                    if blank {
                        has_definition = true;
                    }
                    body.push(remove_indent(
                        next,
                        base_column
                            .saturating_add(current.skip)
                            .saturating_sub(next.column),
                    ));
                    blank = false;
                } else if !blank && !block_start(trimmed.text) {
                    body.push(trimmed);
                } else {
                    break;
                }
                cursor += 1;
            }
            let another = lines.get(cursor).is_some_and(|line| {
                line.trim().column == base_column
                    && list_marker(line.trim().text).is_some_and(|m| m.same_list(marker))
            });
            if blank && another {
                loose = true;
            }
            while body.last().is_some_and(|line| line.text.trim().is_empty()) {
                body.pop();
            }
            if marker.kind == ':' {
                let split = body
                    .iter()
                    .position(|line| line.text.trim().is_empty())
                    .unwrap_or(body.len());
                let term = self.inline_lines(&body[..split], depth + 1)?;
                let definition = self.blocks(body.get(split..).unwrap_or_default(), depth + 1)?;
                definitions.push((term, vec![definition]));
            } else if current.task {
                if let Some(line) = body.first_mut() {
                    let checked = line.text.starts_with("[x]") || line.text.starts_with("[X]");
                    *line = line.tail(3).trim();
                    let mut item = self.blocks(&body, depth + 1)?;
                    let label = Inline::Str(weavon_core::shared::text_from(if checked {
                        "[X]"
                    } else {
                        "[ ]"
                    }));
                    match item.first_mut() {
                        Some(Block::Para(inlines) | Block::Plain(inlines)) => {
                            inlines.splice(..0, [label, Inline::Space]).for_each(drop)
                        }
                        _ => item.insert_at(0, Block::Plain(vec![label])),
                    }
                    items.push(item);
                } else {
                    items.push(vec![]);
                }
            } else {
                items.push(self.list_item(&body, depth + 1)?);
            }
        }
        if marker.kind == ':' {
            if !loose {
                for (_, defs) in &mut definitions {
                    for def in defs {
                        make_plain(def);
                    }
                }
            }
            return Ok((Block::DefinitionList(definitions), cursor));
        }
        loose |= items.iter().any(|item| {
            item.windows(2)
                .any(|pair| matches!(pair, [Block::Para(_), Block::Para(_)]))
        });
        if !loose {
            for item in &mut items {
                make_plain(item);
            }
        }
        Ok((list_block(marker, items), cursor))
    }

    fn list_item(&mut self, lines: &[Line<'s>], depth: usize) -> Result<Vec<Block>> {
        let mut chain = Vec::new();
        let mut lines = lines.to_vec();
        let mut start = 0;
        let mut leading = Vec::new();
        while let Some(first) = lines.get(start).copied() {
            let first = first.trim();
            if first.text.is_empty() {
                start += 1;
                continue;
            }
            if !block_start(first.text) {
                let stop = lines
                    .get(start..)
                    .unwrap_or_default()
                    .iter()
                    .position(|line| line.text.trim().is_empty())
                    .map_or(lines.len(), |offset| start + offset);
                for line in lines.get_mut(start..stop).unwrap_or_default() {
                    *line = line.trim();
                }
                let para = self.inline_lines(lines.at(start..stop), depth + chain.len())?;
                let mut attr = Attr::default();
                if self.sourcepos {
                    set_pos(
                        &mut attr,
                        (first.number, first.column),
                        line_boundary(lines.get(stop.saturating_sub(1)).copied().unwrap_or(first)),
                    );
                }
                leading.push(attrs::block(attr, Block::Para(para)));
                start = stop;
                break;
            }
            if horizontal(first.text) {
                break;
            }
            let Some(marker) =
                list_marker(first.text).filter(|marker| marker.kind != ':' && !marker.task)
            else {
                break;
            };
            if lines
                .get(start + 1..)
                .unwrap_or_default()
                .iter()
                .any(|line| !line.text.trim().is_empty() && line.trim().column <= first.column)
            {
                break;
            }
            self.check_depth(depth + chain.len() + 1)?;
            let last = lines.last().copied().unwrap_or(first);
            let mut attr = Attr::default();
            if self.sourcepos {
                set_pos(&mut attr, (first.number, first.column), line_boundary(last));
            }
            chain.push((marker, attr));
            *lines.at_mut(start) = first.tail(marker.skip);
            for line in lines.get_mut(start + 1..).unwrap_or_default() {
                let width = (first.column + marker.skip).saturating_sub(line.column);
                *line = remove_indent(*line, width);
            }
        }
        leading.extend(self.blocks(lines.get(start..).unwrap_or_default(), depth + chain.len())?);
        let mut blocks = leading;
        for (marker, attr) in chain.into_iter().rev() {
            if !blocks
                .windows(2)
                .any(|pair| matches!(pair, [Block::Para(_), Block::Para(_)]))
            {
                make_plain(&mut blocks);
            }
            blocks = vec![attrs::block(attr, list_block(marker, vec![blocks]))];
        }
        Ok(blocks)
    }
}
