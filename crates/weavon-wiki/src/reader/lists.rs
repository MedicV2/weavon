use crate::CrateResult as Result;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Block, ListAttributes};

use super::Parser;
use crate::Wiki;
use crate::scan::{Scan, attrs};

impl Parser<'_> {
    pub(super) fn html_list(
        &mut self,
        scan: &Scan<'_>,
        start: usize,
        end: usize,
        depth: usize,
        name: &str,
        properties: &str,
    ) -> Result<Block> {
        self.depth(depth)?;
        let mut items = Vec::new();
        let mut at = start;
        while at < end {
            if scan
                .tags
                .get(&at)
                .is_some_and(|tag| !tag.close && tag.name.eq_ignore_ascii_case("li"))
                && let Some(r) = scan.region(at, end)
            {
                let mut blocks = self.block_range(scan, r.body, r.close, depth)?;
                for index in 0..blocks.len() {
                    if (blocks.len() == 1
                        || matches!(
                            blocks.get(index + 1),
                            Some(
                                Block::BulletList(_)
                                    | Block::OrderedList(_)
                                    | Block::DefinitionList(_)
                            )
                        ))
                        && let Block::Para(inlines) = blocks.at_mut(index)
                    {
                        *blocks.at_mut(index) = Block::Plain(std::mem::take(inlines));
                    }
                }
                items.push(blocks);
                at = r.end;
            } else {
                at = scan.skip(at, end);
            }
        }
        if items.is_empty() {
            let mut blocks = self.block_range(scan, start, end, depth)?;
            if blocks.len() == 1 {
                return Ok(blocks.remove_at(0));
            }
        }
        Ok(if name == "ol" {
            let start = attrs(properties)
                .get("start")
                .and_then(|s| s.parse().ok())
                .unwrap_or(1);
            Block::ordered_list(
                ListAttributes {
                    start,
                    ..Default::default()
                },
                items,
            )
        } else {
            Block::BulletList(items)
        })
    }

    pub(super) fn definitions(
        &mut self,
        scan: &Scan<'_>,
        start: usize,
        end: usize,
        depth: usize,
    ) -> Result<(Block, usize)> {
        self.depth(depth)?;
        let mut lines = Vec::new();
        let mut at = start;
        while at < end && weavon_core::shared::str_range(scan.text, at, end).starts_with([':', ';'])
        {
            let stop = self.logical_line(scan, at, end);
            lines.push((at, stop));
            at = stop.saturating_add(1).min(end);
        }
        Ok((self.definition_block(scan, &mut lines, depth)?, at))
    }

    fn definition_block(
        &mut self,
        scan: &Scan<'_>,
        lines: &mut [(usize, usize)],
        depth: usize,
    ) -> Result<Block> {
        self.depth(depth)?;
        let mut terms = Vec::new();
        let mut current = 0;
        while let Some(&(start, end)) = lines.get(current) {
            let mut term = Vec::new();
            if weavon_core::shared::str_range(scan.text, start, end).starts_with(';') {
                let fields = scan.split(start + 1, end, ":");
                term = self.inlines(scan, start + 1, fields.at(0).1, depth)?;
                if fields.len() > 1 {
                    lines[current].0 = fields.at(0).1;
                } else {
                    current += 1;
                }
            }
            let items = self.definition_items(scan, lines, &mut current, 1, depth)?;
            terms.push((term, items));
        }
        Ok(Block::DefinitionList(terms))
    }

    fn definition_items(
        &mut self,
        scan: &Scan<'_>,
        lines: &[(usize, usize)],
        current: &mut usize,
        level: usize,
        depth: usize,
    ) -> Result<Vec<Vec<Block>>> {
        self.depth(depth)?;
        let mut items = Vec::new();
        while let Some(&(start, end)) = lines.get(*current) {
            let (run, content_start) = definition_marker(scan.text, start, end);
            if run < level {
                break;
            }
            let mut content = Vec::new();
            if run == level {
                content = if weavon_core::shared::str_range(scan.text, content_start, end)
                    .starts_with("{{")
                    && scan.region(content_start, end).is_some()
                {
                    self.block_range(scan, content_start, end, depth)?
                } else {
                    vec![Block::Plain(self.inlines(
                        scan,
                        content_start,
                        end,
                        depth,
                    )?)]
                };
                *current += 1;
            }
            if let Some(&(start, end)) = lines.get(*current) {
                let (next, _) = definition_marker(scan.text, start, end);
                if next > level {
                    let nested_level = if run > level { run } else { level + 1 };
                    let nested =
                        self.definition_items(scan, lines, current, nested_level, depth + 1)?;
                    content.push(Block::DefinitionList(vec![(vec![], nested)]));
                }
            }
            items.push(content);
        }
        Ok(items)
    }

    pub(super) fn lists(
        &mut self,
        scan: &Scan<'_>,
        start: usize,
        end: usize,
        depth: usize,
        first: Marker<'_>,
    ) -> (Result<Vec<Block>>, usize) {
        let mut at = start;
        let mut entries = Vec::new();
        while at < end {
            let stop = self.logical_line(scan, at, end);
            let line = weavon_core::shared::str_range(scan.text, at, stop);
            let next = stop.saturating_add(1).min(end);
            if let Some(marker) = list_marker(self.wiki, line) {
                let level = if self.wiki == Wiki::Doku {
                    marker.level.saturating_sub(first.level).saturating_add(1)
                } else {
                    marker.level
                };
                if let Err(error) = self.depth(depth + level) {
                    return (Err(error), next);
                }
                let item_start = stop - marker.body.len();
                if self.wiki == Wiki::Media
                    && let Err(error) = self.check_list_refs(scan, item_start, stop)
                {
                    return (Err(error), next);
                }
                entries.push(ListEntry {
                    extras: vec![],
                    marker,
                    level,
                    start: item_start,
                    end: stop,
                });
            } else if self.wiki == Wiki::Creole && line.trim_start().starts_with("{{{\n") {
                break;
            } else if self.wiki == Wiki::Jira
                && let Some(entry) = entries.last_mut()
                && (line.starts_with("bq. ")
                    || line.starts_with(['{']) && scan.region(at, end).is_some())
            {
                entry.extras.push((at, stop));
            } else if matches!(self.wiki, Wiki::Jira | Wiki::Creole)
                && !self.block_start(scan, at, end, line)
                && let Some(entry) = entries.last_mut()
            {
                entry.end = stop;
            } else {
                break;
            }
            at = next;
        }
        (self.list_level(scan, &entries, &mut 0, 1, depth), at)
    }

    fn check_list_refs(&self, scan: &Scan<'_>, start: usize, end: usize) -> Result<()> {
        let mut at = start;
        while at < end {
            if scan
                .tags
                .get(&at)
                .is_some_and(|tag| tag.name.eq_ignore_ascii_case("ref"))
                && let Some(region) = scan.region(at, end)
                && self.logical_line(scan, region.body, region.close) < region.close
            {
                return Err(crate::BoxError::from(self.ref_error(scan.text, region.end)));
            }
            at = scan.skip(at, end);
        }
        Ok(())
    }

    fn list_level(
        &mut self,
        scan: &Scan<'_>,
        entries: &[ListEntry<'_>],
        current: &mut usize,
        level: usize,
        depth: usize,
    ) -> Result<Vec<Block>> {
        self.depth(depth + level)?;
        let mut lists = Vec::new();
        while let Some(entry) = entries.get(*current).filter(|e| e.level >= level) {
            let ordered = entry.marker.ordered_at(level);
            let mut items = Vec::new();
            while let Some(entry) = entries
                .get(*current)
                .filter(|e| e.level >= level && e.marker.ordered_at(level) == ordered)
            {
                let mut body = Vec::new();
                if entry.level == level {
                    if self.wiki == Wiki::Media
                        && weavon_core::shared::str_range(scan.text, entry.start, entry.end)
                            .starts_with("{{")
                        && !weavon_core::shared::str_range(scan.text, entry.start, entry.end)
                            .starts_with("{{{")
                        && scan.region(entry.start, entry.end).is_some()
                    {
                        body = self.block_range(scan, entry.start, entry.end, depth + level)?;
                    } else {
                        let content = self.inlines(scan, entry.start, entry.end, depth + level)?;
                        body.push(if self.wiki == Wiki::Jira {
                            Block::Para(content)
                        } else {
                            Block::Plain(content)
                        });
                    }
                    for &(start, end) in &entry.extras {
                        body.extend(self.block_range(scan, start, end, depth + level)?);
                    }
                    *current += 1;
                }
                while let Some(entry) = entries
                    .get(*current)
                    .filter(|e| e.level > level && e.marker.ordered_at(level) == ordered)
                {
                    if self.wiki == Wiki::Media
                        && matches!(entry.marker.run.as_bytes().get(level), Some(b':' | b';'))
                    {
                        body.extend(self.list_definitions(scan, entries, current, level, depth)?);
                    } else {
                        body.extend(self.list_level(scan, entries, current, level + 1, depth)?);
                    }
                }
                items.push(body);
            }
            lists.push(if ordered {
                Block::ordered_list(ListAttributes::default(), items)
            } else {
                Block::BulletList(items)
            });
        }
        Ok(lists)
    }

    fn list_definitions(
        &mut self,
        scan: &Scan<'_>,
        entries: &[ListEntry<'_>],
        current: &mut usize,
        level: usize,
        depth: usize,
    ) -> Result<Vec<Block>> {
        let mut lines = Vec::new();
        let mut blocks = Vec::new();
        let prefix = &entries[*current].marker.run.as_bytes()[..level];
        while let Some(entry) = entries.get(*current) {
            let run = entry.marker.run.as_bytes();
            if !run.starts_with(prefix) || !matches!(run.get(level), Some(b':' | b';')) {
                break;
            }
            let start = entry.marker.run.as_ptr() as usize - scan.text.as_ptr() as usize + level;
            if let Some((math, next)) = self.display_math(scan, start, entry.end)
                && next == entry.end
            {
                if !lines.is_empty() {
                    blocks.push(self.definition_block(scan, &mut lines, depth + level + 1)?);
                    lines.clear();
                }
                blocks.push(math);
            } else {
                lines.push((start, entry.end));
            }
            *current += 1;
        }
        if !lines.is_empty() {
            blocks.push(self.definition_block(scan, &mut lines, depth + level + 1)?);
        }
        Ok(blocks)
    }
}

fn definition_marker(text: &str, start: usize, end: usize) -> (usize, usize) {
    let mut line = weavon_core::shared::str_range(text, start, end);
    let mut level = 0;
    while let Some(body) = line.strip_prefix(':') {
        level += 1;
        line = body.trim_start_matches([' ', '\t']);
    }
    (level, end - line.len())
}

#[derive(Clone, Copy)]
pub(super) struct Marker<'a> {
    run: &'a str,
    level: usize,
    body: &'a str,
}

impl Marker<'_> {
    fn ordered_at(self, level: usize) -> bool {
        let marker = self
            .run
            .as_bytes()
            .get(level - 1)
            .or(self.run.as_bytes().first());
        matches!(marker, Some(b'#')) || self.run == "d-"
    }
}

struct ListEntry<'a> {
    extras: Vec<(usize, usize)>,
    marker: Marker<'a>,
    level: usize,
    start: usize,
    end: usize,
}

pub(super) fn list_start(wiki: Wiki, line: &str) -> Option<Marker<'_>> {
    list_marker(wiki, line).filter(|marker| wiki != Wiki::Creole || marker.level == 1)
}

fn list_marker(wiki: Wiki, line: &str) -> Option<Marker<'_>> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let leading = line.len() - trimmed.len();
    let initial = *trimmed.as_bytes().first()?;
    if wiki == Wiki::Doku {
        if leading < 2
            || !matches!(initial, b'*' | b'-')
            || !weavon_core::shared::str_from(trimmed, 1).starts_with(char::is_whitespace)
        {
            return None;
        }
        return Some(Marker {
            run: if initial == b'-' { "d-" } else { "*" },
            level: leading / 2,
            body: weavon_core::shared::str_from(trimmed, 1).trim_start(),
        });
    }
    if wiki != Wiki::Creole && leading != 0
        || !matches!(initial, b'*' | b'#') && !(wiki == Wiki::Jira && initial == b'-')
    {
        return None;
    }
    let run = if wiki == Wiki::Creole {
        trimmed.bytes().take_while(|&b| b == initial).count()
    } else if initial == b'-' {
        1
    } else {
        trimmed
            .bytes()
            .take_while(|b| {
                matches!(b, b'*' | b'#') || wiki == Wiki::Media && matches!(b, b':' | b';')
            })
            .count()
    };
    let body = weavon_core::shared::str_from(trimmed, run);
    if wiki == Wiki::Jira && !body.starts_with(char::is_whitespace) {
        return None;
    }
    if wiki == Wiki::Creole && matches!(body.as_bytes().first(), Some(b'}' | b',' | b'.')) {
        return None;
    }
    Some(Marker {
        run: weavon_core::shared::str_to(trimmed, run),
        level: run,
        body: body.trim_start(),
    })
}
