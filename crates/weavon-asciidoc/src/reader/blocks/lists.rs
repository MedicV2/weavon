use std::path::Path;

use crate::CrateResult as Result;
use weavon_ast::{Attr, Block, ListAttributes, ListNumberStyle};

use super::{Sections, State, attrs, interrupt, is_comment, pending};

impl State<'_> {
    #[allow(
        clippy::too_many_arguments,
        reason = "the cursor, the path, the attributes and the list scope are separate inputs"
    )]
    pub(super) fn list(
        &mut self,
        lines: &[&str],
        i: &mut usize,
        path: &Path,
        attributes: &attrs::Attributes<'_>,
        first: Marker<'_>,
        depth: usize,
        scope: ListScope<'_>,
    ) -> Result<Block> {
        self.depth(depth)?;
        let mode = self.context.compat_mode();
        let mut items = Vec::new();
        while let Some(current) = lines
            .get(*i)
            .and_then(|line| marker(line))
            .filter(|current| current.kind == first.kind && current.level == first.level)
        {
            let mut text = current.text.to_owned();
            *i += 1;
            while let Some(line) = lines
                .get(*i)
                .filter(|line| !interrupt(line, false, mode) && line.trim() != "+")
            {
                if !is_comment(line.trim_start()) {
                    text.push('\n');
                    text.push_str(line.trim());
                }
                *i += 1;
            }
            for (task, mark) in [("[x] ", "☒ "), ("[*] ", "☒ "), ("[ ] ", "☐ ")] {
                if let Some(rest) = text.strip_prefix(task) {
                    text = weavon_data::concat2(mark, rest);
                    break;
                }
            }
            let mut item = vec![Block::Para(self.inlines(&text, depth)?)];
            loop {
                let mut next = *i;
                while lines.get(next).is_some_and(|line| line.trim().is_empty()) {
                    next += 1;
                }
                if lines.get(next).is_some_and(|line| line.trim() == "+") {
                    next += 1;
                    if self.attribute_entry(lines, &mut next) {
                        *i = next;
                        continue;
                    }
                    let attr = pending(lines, &mut next, mode);
                    if next >= lines.len() {
                        *i = next;
                        break;
                    }
                    self.block(
                        lines,
                        &mut next,
                        path,
                        (depth, Sections::Restricted),
                        attr,
                        &mut item,
                    )?;
                    *i = next;
                    continue;
                }
                if next == *i
                    && let Some((term, count, "")) =
                        lines.get(next).and_then(|line| definition(line))
                {
                    if scope.definition == Some(count) && first.kind != ListKind::Bullet {
                        break;
                    }
                    if lines
                        .get(next + 1)
                        .and_then(|line| marker(line))
                        .is_some_and(|child| {
                            child.kind == first.kind
                                && child.level == first.level
                                && child.indent <= first.indent
                        })
                    {
                        let term = self.inlines(term, depth)?;
                        item.push(Block::DefinitionList(vec![(term, vec![vec![]])]));
                        *i += 1;
                    } else if scope.definition == Some(count) {
                        break;
                    } else if let Some((child, child_count, "")) =
                        lines.get(next + 1).and_then(|line| definition(line))
                        && child_count > count
                        && lines
                            .get(next + 2)
                            .and_then(|line| marker(line))
                            .is_some_and(|child| {
                                child.kind == first.kind && child.level == first.level
                            })
                    {
                        let name = self.inlines(term, depth)?;
                        let label = self.inlines(child, depth + 1)?;
                        let nested = Block::DefinitionList(vec![(label, vec![vec![]])]);
                        item.push(Block::DefinitionList(vec![(name, vec![vec![nested]])]));
                        *i += 2;
                    } else {
                        item.push(self.definitions(lines, i, path, count, depth + 1)?);
                    }
                    continue;
                }
                let mut nested = next;
                let attr = pending(lines, &mut nested, mode);
                if let Some(child) = lines.get(nested).and_then(|line| marker(line)) {
                    if scope.parent.is_some_and(|parent| {
                        child.kind == parent.kind
                            && child.level == parent.level
                            && child.indent <= parent.indent
                    }) {
                        break;
                    }
                    if child.level > first.level
                        || child.kind != first.kind
                            && child.level >= first.level
                            && (child.indent > first.indent
                                || next == *i && child.indent == first.indent)
                    {
                        item.push(self.list(
                            lines,
                            &mut nested,
                            path,
                            &attr,
                            child,
                            depth + 1,
                            ListScope {
                                parent: Some(first),
                                ..scope
                            },
                        )?);
                        *i = nested;
                        continue;
                    }
                    if child.kind == first.kind
                        && child.level == first.level
                        && nested == next
                        && next == *i
                    {
                        *i = next;
                    }
                }
                break;
            }
            items.push(item);
        }
        let style = weavon_ast::match_name! { attributes.style(),
            "arabic" => ListNumberStyle::Decimal,
            "loweralpha" => ListNumberStyle::LowerAlpha,
            "upperalpha" => ListNumberStyle::UpperAlpha,
            "lowerroman" => ListNumberStyle::LowerRoman,
            "upperroman" => ListNumberStyle::UpperRoman,
            _ => ListNumberStyle::DefaultStyle,
        };
        let options = ListAttributes {
            start: attributes
                .attr
                .get("start")
                .and_then(|value| value.parse().ok())
                .unwrap_or(first.start),
            style,
            ..ListAttributes::default()
        };
        Ok(match first.kind {
            ListKind::Bullet => Block::BulletList(items),
            ListKind::Ordered => Block::ordered_list(options, items),
            ListKind::Callout => Block::div(
                Attr::new(
                    "",
                    vec![weavon_core::shared::text_from("callout-list")],
                    vec![],
                ),
                vec![Block::ordered_list(options, items)],
            ),
        })
    }

    pub(super) fn definitions(
        &mut self,
        lines: &[&str],
        i: &mut usize,
        path: &Path,
        count: usize,
        depth: usize,
    ) -> Result<Block> {
        self.depth(depth)?;
        let mode = self.context.compat_mode();
        let mut entries = Vec::new();
        while let Some((term, current, content)) = lines
            .get(*i)
            .and_then(|line| definition(line))
            .filter(|(_, current, _)| *current == count)
        {
            let _ = current;
            let term = self.inlines(term, depth)?;
            *i += 1;
            let mut body = Vec::new();
            if !content.is_empty() {
                let mut paragraph = content.to_owned();
                while let Some(line) = lines
                    .get(*i)
                    .filter(|line| !interrupt(line, false, mode) && line.trim() != "+")
                {
                    paragraph.push('\n');
                    paragraph.push_str(line.trim());
                    *i += 1;
                }
                body.push(Block::Para(self.inlines(&paragraph, depth)?));
            }
            loop {
                let mut next = *i;
                while lines.get(next).is_some_and(|line| line.trim().is_empty()) {
                    next += 1;
                }
                let Some(line) = lines.get(next) else {
                    break;
                };
                if let Some((_, child, _)) = definition(line) {
                    if child > count {
                        body.push(self.definitions(lines, &mut next, path, child, depth + 1)?);
                        *i = next;
                        continue;
                    }
                    if child == count {
                        *i = next;
                    }
                    break;
                }
                if next == *i
                    && let Some(marker) = marker(line)
                {
                    body.push(self.list(
                        lines,
                        &mut next,
                        path,
                        &attrs::Attributes::default(),
                        marker,
                        depth + 1,
                        ListScope {
                            definition: Some(count),
                            ..ListScope::default()
                        },
                    )?);
                } else if line.trim() == "+" {
                    next += 1;
                    if self.attribute_entry(lines, &mut next) {
                        *i = next;
                        continue;
                    }
                    let attr = pending(lines, &mut next, mode);
                    if next < lines.len() {
                        self.block(
                            lines,
                            &mut next,
                            path,
                            (depth, Sections::Restricted),
                            attr,
                            &mut body,
                        )?;
                    }
                } else if !interrupt(line, false, mode)
                    && (matches!(body.last(), Some(Block::DefinitionList(_)))
                        || body.is_empty() && next == *i)
                {
                    let start = next;
                    next += 1;
                    while lines
                        .get(next)
                        .is_some_and(|line| !interrupt(line, false, mode))
                    {
                        next += 1;
                    }
                    let paragraph = lines
                        .get(start..next)
                        .unwrap_or_default()
                        .iter()
                        .filter(|line| !is_comment(line.trim_start()))
                        .copied()
                        .collect::<Vec<_>>()
                        .join("\n");
                    body.push(Block::Para(self.inlines(&paragraph, depth)?));
                } else {
                    break;
                }
                *i = next;
            }
            entries.push((term, vec![body]));
        }
        Ok(Block::DefinitionList(entries))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListKind {
    Bullet,
    Ordered,
    Callout,
}

#[derive(Clone, Copy)]
pub(super) struct Marker<'a> {
    kind: ListKind,
    level: usize,
    start: i64,
    text: &'a str,
    indent: usize,
}

#[derive(Clone, Copy, Default)]
pub(super) struct ListScope<'a> {
    parent: Option<Marker<'a>>,
    definition: Option<usize>,
}

pub(super) fn marker(line: &str) -> Option<Marker<'_>> {
    let indent = line.len() - line.trim_start().len();
    let line = line.trim_start();
    let split = line.find([' ', '\t'])?;
    let tag = weavon_core::shared::str_to(line, split);
    let text = weavon_core::shared::str_from(line, split).trim_start();
    let (kind, level, start) = match tag.as_bytes().first()? {
        b'*' if tag.bytes().all(|ch| ch == b'*') => (ListKind::Bullet, tag.len(), 1),
        b'-' if tag == "-" => (ListKind::Bullet, 1, 1),
        b'.' if tag.bytes().all(|ch| ch == b'.') => (ListKind::Ordered, tag.len(), 1),
        b'<' if tag == "<.>" => (ListKind::Callout, 1, 1),
        b'<' => (
            ListKind::Callout,
            1,
            weavon_core::shared::str_from(tag, 1)
                .strip_suffix('>')?
                .parse()
                .ok()?,
        ),
        b'0'..=b'9' => (ListKind::Ordered, 1, tag.strip_suffix('.')?.parse().ok()?),
        _ => return None,
    };
    Some(Marker {
        kind,
        level,
        start,
        text,
        indent,
    })
}

pub(super) fn definition(line: &str) -> Option<(&str, usize, &str)> {
    #[cfg(test)]
    super::super::DEFINITION_CHECKS.with(|checks| checks.set(checks.get() + 1));
    let line = line.trim();
    let (term, rest) = line.split_once("::")?;
    let content = rest.trim_start_matches(':');
    let count = 2 + rest.len() - content.len();
    (!term.is_empty()
        && !term.contains([':', '[', ']'])
        && (content.is_empty() || content.starts_with([' ', '\t'])))
    .then(|| (term, count, content.trim()))
}

pub(super) fn callouts(text: &str) -> String {
    let mut result = String::new();
    let mut tail = text;
    let mut next = 1;
    while let Some((prefix, rest)) = tail.split_once('<') {
        result.push_str(prefix);
        if let Some(end) = rest.as_bytes().iter().take(4).position(|ch| *ch == b'>') {
            let value = weavon_core::shared::str_to(rest, end);
            let number = if value == "." {
                Some(next)
            } else {
                value.parse::<u32>().ok()
            };
            if let Some(number) = number.filter(|number| (1..=20).contains(number)) {
                if let Some(mark) = char::from_u32(0x245f + number) {
                    result.push(mark);
                }
                next = number + 1;
                tail = weavon_core::shared::str_from(rest, end + 1);
                continue;
            }
        }
        result.push('<');
        tail = rest;
    }
    result.push_str(tail);
    result
}

pub(super) fn ordered_style(style: &str) -> bool {
    weavon_ast::is_name!(
        style,
        "arabic" | "loweralpha" | "upperalpha" | "lowerroman" | "upperroman"
    )
}
