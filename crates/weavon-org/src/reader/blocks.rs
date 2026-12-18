mod boundaries;
mod greater;
mod sections;

use weavon_ast::SortCold as _;
use weavon_ast::slicing::SliceExt as _;

use crate::CrateResult as Result;
use weavon_ast::{Attr, Block, Format, Inline, MetaValue};
use weavon_core::Extension;

use super::Parser;
use super::directives::{Affiliated, block_parameters, directive};
use super::lists::{ItemTightness, marker};
use super::tables::grid_table_len;

pub(super) use self::boundaries::Boundaries;
use self::greater::{code_attributes, raw_org, result_range};
pub(super) use self::greater::{language, silent_greater_block};
use self::sections::{heading_properties, planning_block, property};

pub(super) fn heading(line: &str) -> Option<(i64, &str)> {
    let title = line.trim_start_matches('*');
    let level = line.len() - title.len();
    (level > 0 && title.starts_with([' ', '\t'])).then(|| (level as i64, title.trim()))
}

pub(super) fn heading_tags(title: &str) -> (&str, Vec<&str>) {
    let Some((text, tags)) = title
        .rsplit_once(char::is_whitespace)
        .or_else(|| title.starts_with(':').then_some(("", title)))
    else {
        return (title, vec![]);
    };
    let Some(tags) = tags
        .strip_prefix(':')
        .and_then(|tags| tags.strip_suffix(':'))
    else {
        return (title, vec![]);
    };
    let tags = tags.split(':').collect::<Vec<_>>();
    if tags.iter().all(|tag| {
        !tag.is_empty()
            && tag
                .chars()
                .all(|c| c.is_alphanumeric() || "_@#%".contains(c))
    }) {
        (text.trim_end(), tags)
    } else {
        (title, vec![])
    }
}

pub(super) fn block_mark<'a>(line: &'a str, prefix: &str) -> Option<(&'a str, &'a str)> {
    let line = line.trim_start();
    if !line.get(..prefix.len())?.eq_ignore_ascii_case(prefix) {
        return None;
    }
    let tail = line.get(prefix.len()..)?;
    let (name, args) = tail.split_once(char::is_whitespace).unwrap_or((tail, ""));
    (!name.is_empty()).then(|| (name, args.trim()))
}

pub(super) fn note_definition(line: &str) -> Option<(&str, &str)> {
    let (label, body) = line.strip_prefix("[fn:")?.split_once(']')?;
    (!label.is_empty()
        && label
            .chars()
            .all(|c| c.is_alphanumeric() || "-_".contains(c))
        && (body.is_empty() || body.starts_with(char::is_whitespace)))
    .then(|| (label, body.trim_start()))
}

fn drawer(line: &str) -> Option<&str> {
    let name = line.trim().strip_prefix(':')?.strip_suffix(':')?;
    (!name.contains(|c: char| c == ':' || c.is_whitespace())).then_some(name)
}

pub(super) fn fixed(line: &str) -> Option<&str> {
    let text = line.trim_start().strip_prefix(':')?;
    if text.is_empty() {
        Some(text)
    } else {
        text.strip_prefix(' ')
    }
}

fn rule(line: &str) -> bool {
    let line = line.trim();
    line.len() >= 5 && line.bytes().all(|b| b == b'-')
}

fn needs_newline_to_end_a_block(line: &str) -> bool {
    line.trim_start() == "#" || rule(line) || drawer(line).is_some()
}

pub(super) fn comment_with_text(line: &str) -> bool {
    comment(line) && line.trim() != "#"
}

pub(super) fn comment(line: &str) -> bool {
    line.trim_start()
        .strip_prefix('#')
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

fn latex_env(line: &str) -> Option<&str> {
    latex_name(line.trim_start().strip_prefix("\\begin{")?)
}

/// Returns `true` for a LaTeX math environment, which Org reads as inline text.
pub(super) fn math_environment(name: &str) -> bool {
    weavon_ast::is_name!(
        name.trim_end_matches('*'),
        "equation"
            | "align"
            | "gather"
            | "multline"
            | "flalign"
            | "alignat"
            | "eqnarray"
            | "displaymath"
            | "math"
    )
}

/// Returns the name of a dynamic block start line `#+BEGIN: NAME PARAMETERS`
/// and its parameters.
fn dynamic_block(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim_start();
    if !rest.get(..8)?.eq_ignore_ascii_case("#+begin:") {
        return None;
    }
    let rest = weavon_core::shared::str_from(rest, 8).trim();
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    (!name.is_empty()).then(|| (name, args.trim()))
}

fn dynamic_end(line: &str) -> bool {
    line.trim().eq_ignore_ascii_case("#+end:")
}

pub(super) fn latex_name(text: &str) -> Option<&str> {
    let len = text
        .bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || b"*-_".contains(byte))
        .count();
    (len > 0 && text.as_bytes().get(len) == Some(&b'}'))
        .then(|| weavon_core::shared::str_to(text, len))
}

fn planning_entries(mut line: &str) -> Vec<(&str, &str)> {
    let mut entries = Vec::new();
    while let Some((key, rest)) = line.trim_start().split_once(char::is_whitespace) {
        let rest = rest.trim_start();
        let end = match (key, rest.as_bytes().first()) {
            ("SCHEDULED:" | "DEADLINE:" | "CLOSED:", Some(b'<')) => rest.find('>'),
            ("SCHEDULED:" | "DEADLINE:" | "CLOSED:", Some(b'[')) => rest.find(']'),
            _ => None,
        };
        let Some(end) = end else { break };
        if !rest.get(1..11).is_some_and(|date| {
            date.bytes().enumerate().all(|(i, byte)| {
                if matches!(i, 4 | 7) {
                    byte == b'-'
                } else {
                    byte.is_ascii_digit()
                }
            })
        }) {
            break;
        }
        entries.push((key, rest.at(..=end)));
        line = weavon_core::shared::str_from(rest, end + 1);
    }
    entries.sort_cold_by_key(|(key, _)| *key);
    entries
}

fn lookup_pos(entries: &[(usize, usize)], pos: usize) -> Option<usize> {
    entries
        .binary_search_by_key(&pos, |&(k, _)| k)
        .ok()
        .map(|i| entries[i].1)
}

struct SourceWalk<'t> {
    output: Vec<Block>,
    index: usize,
    excluded: Option<i64>,
    selection: Option<Vec<bool>>,
    selected: bool,
    step_start: usize,
    step_len: usize,
    tightness: Option<(&'t mut ItemTightness, usize)>,
}

impl SourceWalk<'_> {
    fn push_step(&mut self) {
        if let Some((ref mut tightness, base)) = self.tightness
            && self.output.len() > self.step_len
        {
            tightness.push_blocks(
                base + self.step_start,
                base + self.index,
                self.output.at(self.step_len..),
            );
        }
    }
}

impl Parser<'_> {
    /// Reads the blocks of a document or of the body of a block. In Pandoc,
    /// text that a list follows directly is plain in such a body when the body
    /// is inside a bullet or ordered list item.
    pub(super) fn blocks(&mut self, lines: &[&str], depth: usize) -> Result<Vec<Block>> {
        let mut tightness = ItemTightness::default();
        let blank_or_end_after = std::mem::replace(&mut self.blank_or_end_after, true);
        let blocks = self.source_blocks(
            lines,
            depth,
            depth == 0 && self.select_active,
            false,
            self.in_plain_item.then_some((&mut tightness, 0)),
            self.in_plain_item,
        );
        self.blank_or_end_after = blank_or_end_after;
        let mut blocks = blocks?;
        tightness.plain_before_lists(&mut blocks);
        Ok(blocks)
    }

    /// Reads the blocks of a list item from `lines[start..]` and updates
    /// `tightness` for paragraphs at this level.
    pub(super) fn item_blocks_from(
        &mut self,
        lines: &[&str],
        start: usize,
        boundaries: &Boundaries,
        depth: usize,
        tightness: &mut ItemTightness,
    ) -> Result<Vec<Block>> {
        self.source_blocks_inner(
            lines,
            start,
            boundaries,
            depth,
            false,
            false,
            Some((tightness, 0)),
            false,
        )
    }

    pub(super) fn source_blocks(
        &mut self,
        lines: &[&str],
        depth: usize,
        filter: bool,
        final_plain: bool,
        tightness: Option<(&mut ItemTightness, usize)>,
        in_list_item_body: bool,
    ) -> Result<Vec<Block>> {
        self.check_depth(depth)?;
        let boundaries = Boundaries::new(lines);
        // Block bodies and included files are read on their own, outside of
        // any list item.
        let item = (
            std::mem::take(&mut self.item_offset),
            self.item_parent.take(),
            std::mem::take(&mut self.moved_columns),
        );
        let blocks = self.source_blocks_inner(
            lines,
            0,
            &boundaries,
            depth,
            filter,
            final_plain,
            tightness,
            in_list_item_body,
        );
        (self.item_offset, self.item_parent, self.moved_columns) = item;
        blocks
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the list reader needs tightness tracking for blocks at this level only"
    )]
    fn source_blocks_inner(
        &mut self,
        lines: &[&str],
        start_index: usize,
        boundaries: &Boundaries,
        depth: usize,
        filter: bool,
        final_plain: bool,
        tightness: Option<(&mut ItemTightness, usize)>,
        in_list_item_body: bool,
    ) -> Result<Vec<Block>> {
        self.check_depth(depth)?;
        let selection = filter.then(|| self.selected_headings(lines, boundaries));
        let leading = (depth == 0)
            .then(|| lines.iter().position(|line| !comment(line)))
            .flatten();
        let mut walk = SourceWalk {
            output: Vec::new(),
            index: start_index,
            excluded: None,
            selected: selection.is_none(),
            selection,
            step_start: start_index,
            step_len: 0,
            tightness,
        };
        while let Some(&line) = lines.get(walk.index) {
            walk.push_step();
            walk.step_start = walk.index;
            walk.step_len = walk.output.len();
            if let Some((level, title)) = heading(line) {
                self.heading_line(&mut walk, lines, boundaries, level, title, depth)?;
                continue;
            }
            if walk.excluded.is_some() || (!walk.selected && directive(line).is_none()) {
                walk.index = boundaries.opaque_end(walk.index).unwrap_or(walk.index) + 1;
                continue;
            }
            // A comment line and a fixed-width line need a newline, so the
            // last line of an included file without one is text.
            if self.is_unterminated_last_line(line)
                && (comment_with_text(line) || fixed(line).is_some())
            {
                walk.output
                    .push(Block::Plain(self.inlines(line.trim(), depth + 1)?));
                walk.index += 1;
                continue;
            }
            if line.trim().is_empty() || (comment(line) && !self.is_unterminated_include_end(line))
            {
                walk.index += 1;
                continue;
            }
            if note_definition(line).is_some() {
                self.note_lines(&mut walk, lines, boundaries, depth)?;
                continue;
            }
            let start = walk.index;
            let mut affiliated = Affiliated::default();
            while lines
                .get(walk.index)
                .is_some_and(|line| affiliated.read(line))
            {
                walk.index += 1;
            }
            let Some(&line) = lines.get(walk.index) else {
                walk.output.extend(
                    lines
                        .get(start..walk.index)
                        .unwrap_or_default()
                        .iter()
                        .map(|line| raw_org(line)),
                );
                break;
            };
            if self.table_lines(
                &mut walk,
                lines,
                start,
                in_list_item_body,
                &affiliated,
                depth,
            )? {
                continue;
            }
            if self.begin_block(&mut walk, lines, boundaries, line, &affiliated, depth)? {
                continue;
            }
            if start < walk.index {
                if line.trim_start().starts_with("[[")
                    && line.trim_end().ends_with("]]")
                    && self.paragraph_end(lines, boundaries, walk.index) == walk.index + 1
                    && (walk.index + 1 < lines.len()
                        || self.blank_or_end_after
                        || self.item_parent.is_none())
                {
                    let inlines = self.inlines(line.trim(), depth + 1)?;
                    if let [Inline::Image(_)] = inlines.as_slice() {
                        walk.output.push(self.figure(inlines, &affiliated, depth)?);
                        walk.index += 1;
                        continue;
                    }
                }
                walk.output
                    .extend(lines.at(start..walk.index).iter().map(|line| raw_org(line)));
                continue;
            }
            if let Some((key, value)) = directive(line) {
                let blocks = self.keyword(line, key, value, depth, walk.index + 1)?;
                if key.eq_ignore_ascii_case("include")
                    && !blocks.is_empty()
                    && let Some((ref mut tightness, _)) = walk.tightness
                {
                    tightness.separate();
                }
                walk.output.extend(blocks);
                walk.index += 1;
                continue;
            }
            if line.trim_start().starts_with("#+") {
                walk.output.push(raw_org(line));
                walk.index += 1;
                continue;
            }
            if self.drawer_block(&mut walk, lines, boundaries, line, leading, depth)? {
                continue;
            }
            if self.fixed_lines(&mut walk, lines, line) {
                continue;
            }
            if rule(line) && !self.is_unterminated_include_end(line) {
                walk.output.push(Block::HorizontalRule);
                walk.index += 1;
                continue;
            }
            if let Some(item) = marker(line, self.enabled(Extension::FancyLists)) {
                let (block, count, ended) =
                    self.list(lines, walk.index, boundaries, item, depth)?;
                walk.output.push(block);
                walk.index += count;
                if self.in_plain_item && !ended {
                    walk.index = self.after_nested_list(
                        lines,
                        walk.index,
                        boundaries,
                        &mut walk.output,
                        depth,
                    )?;
                }
                continue;
            }
            if self.latex_block(&mut walk, lines, boundaries, line) {
                continue;
            }
            walk.index = self.paragraph_end(lines, boundaries, walk.index);
            let paragraph = lines.get(start..walk.index).unwrap_or_default().join("\n");
            let inlines = self.inlines(&paragraph, depth + 1)?;
            if !inlines.is_empty() {
                walk.output
                    .push(if final_plain && walk.index == lines.len() {
                        Block::Plain(inlines)
                    } else {
                        Block::Para(inlines)
                    });
            }
        }
        walk.push_step();
        self.flatten_sections(walk.output, depth)
    }

    fn heading_line(
        &mut self,
        walk: &mut SourceWalk<'_>,
        lines: &[&str],
        boundaries: &Boundaries,
        level: i64,
        title: &str,
        depth: usize,
    ) -> Result<()> {
        if walk.excluded.is_some_and(|old| level > old) {
            walk.index += 1;
            return Ok(());
        }
        walk.excluded = None;
        let (text, tags) = heading_tags(title);
        if text == "COMMENT"
            || text.starts_with("COMMENT ")
            || tags
                .iter()
                .any(|tag| self.exclude.iter().any(|excluded| excluded == tag))
            || (tags.contains(&"ARCHIVE") && self.setting("arch", "headline") == "nil")
        {
            walk.excluded = Some(level);
            walk.index += 1;
            return Ok(());
        }
        walk.selected = walk
            .selection
            .as_ref()
            .is_none_or(|entries| entries.copy_at(walk.index));
        if !walk.selected {
            walk.index += 1;
            return Ok(());
        }
        walk.index += 1;
        let planning = lines
            .get(walk.index)
            .map_or_else(Vec::new, |line| planning_entries(line));
        walk.index += usize::from(!planning.is_empty());
        let mut attr = Attr::default();
        if lines
            .get(walk.index)
            .and_then(|line| drawer(line))
            .is_some_and(|name| name.eq_ignore_ascii_case("properties"))
            && let Some(end) = boundaries.drawers.copy_at(walk.index)
        {
            attr = heading_properties(lines.get(walk.index + 1..end).unwrap_or_default());
            walk.index = end + 1;
        }
        walk.output
            .push(self.header(level, text, &tags, attr, depth)?);
        if !planning.is_empty() && self.setting("p", "nil") == "t" {
            walk.output.push(planning_block(planning));
        }
        if tags.contains(&"ARCHIVE") && self.setting("arch", "headline") == "headline" {
            walk.excluded = Some(level);
        }
        Ok(())
    }

    fn note_lines(
        &mut self,
        walk: &mut SourceWalk<'_>,
        lines: &[&str],
        boundaries: &Boundaries,
        depth: usize,
    ) -> Result<()> {
        let end = boundaries.note_end(lines, walk.index, self.enabled(Extension::FancyLists));
        walk.index += 1;
        while walk.index < end {
            if let Some((key, value)) = directive(lines.get(walk.index).copied().unwrap_or(""))
                && super::directives::document_directive(key)
            {
                self.keyword(lines.copy_at(walk.index), key, value, depth, walk.index + 1)?;
            }
            walk.index = boundaries.opaque_end(walk.index).unwrap_or(walk.index) + 1;
        }
        Ok(())
    }

    fn table_lines(
        &mut self,
        walk: &mut SourceWalk<'_>,
        lines: &[&str],
        start: usize,
        in_list_item_body: bool,
        affiliated: &Affiliated<'_>,
        depth: usize,
    ) -> Result<bool> {
        let line = lines[walk.index];
        // In Pandoc, the first line of a block body inside a bullet or
        // ordered item cannot start a table. Keywords before a table in
        // that position stay raw blocks.
        let first_element = in_list_item_body && start == 0;
        let table_start = !(first_element && start == walk.index);
        let no_keywords = Affiliated::default();
        if table_start
            && let Some(count) = grid_table_len(lines.get(walk.index..).unwrap_or_default())
        {
            if first_element {
                walk.output
                    .extend(lines[start..walk.index].iter().map(|line| raw_org(line)));
            }
            walk.output.push(
                self.grid_table(
                    lines
                        .get(walk.index..walk.index + count)
                        .unwrap_or_default(),
                    if first_element {
                        &no_keywords
                    } else {
                        affiliated
                    },
                    depth,
                )?,
            );
            walk.index += count;
            return Ok(true);
        }
        if table_start && line.trim_start().starts_with('|') {
            let first = walk.index;
            while lines
                .get(walk.index)
                .is_some_and(|line| line.trim_start().starts_with('|'))
            {
                walk.index += 1;
            }
            if first_element {
                walk.output
                    .extend(lines[start..first].iter().map(|line| raw_org(line)));
            }
            walk.output.push(self.table(
                lines.get(first..walk.index).unwrap_or_default(),
                if first_element {
                    &no_keywords
                } else {
                    affiliated
                },
                depth,
            )?);
            return Ok(true);
        }
        Ok(false)
    }

    fn begin_block(
        &mut self,
        walk: &mut SourceWalk<'_>,
        lines: &[&str],
        boundaries: &Boundaries,
        line: &str,
        affiliated: &Affiliated<'_>,
        depth: usize,
    ) -> Result<bool> {
        if let Some((name, args)) = block_mark(line, "#+begin_")
            && let Some(end) = boundaries.block_end(walk.index)
        {
            let parsed = self.greater(
                name,
                args,
                lines.get(walk.index + 1..end).unwrap_or_default(),
                affiliated,
                depth,
            )?;
            walk.index = end + 1;
            walk.output.extend(parsed);
            if name.eq_ignore_ascii_case("src")
                && let Some((res_start, res_finish)) = result_range(
                    lines,
                    boundaries,
                    walk.index,
                    self.enabled(Extension::FancyLists),
                )
            {
                walk.push_step();
                let attr = code_attributes("src", args, affiliated).map(|(attr, _)| attr);
                if matches!(
                    attr.as_ref().and_then(|attr| attr.get("exports")),
                    Some("results" | "both")
                ) {
                    let result_lines = lines.get(res_start..res_finish).unwrap_or_default();
                    let result_blocks = if let Some((ref mut tightness, base)) = walk.tightness {
                        let result_boundaries = Boundaries::new(result_lines);
                        self.source_blocks_inner(
                            result_lines,
                            0,
                            &result_boundaries,
                            depth + 1,
                            false,
                            false,
                            Some((tightness, base + res_start)),
                            false,
                        )?
                    } else {
                        self.blocks(result_lines, depth + 1)?
                    };
                    walk.output.extend(result_blocks);
                }
                walk.index = res_finish;
                walk.step_start = walk.index;
                walk.step_len = walk.output.len();
            }
            return Ok(true);
        }
        if let Some((name, args)) = dynamic_block(line)
            && let Some(end) = lookup_pos(&boundaries.dynamic, walk.index)
        {
            let body = self.body_blocks(
                lines.get(walk.index + 1..end).unwrap_or_default(),
                depth + 1,
            )?;
            let mut attr = Attr::new("", vec![weavon_core::shared::text_from(name)], vec![]);
            attr.attributes.extend(block_parameters(args));
            walk.output.push(Block::div(attr, body));
            walk.index = end + 1;
            return Ok(true);
        }
        Ok(false)
    }

    fn drawer_block(
        &mut self,
        walk: &mut SourceWalk<'_>,
        lines: &[&str],
        boundaries: &Boundaries,
        line: &str,
        leading: Option<usize>,
        depth: usize,
    ) -> Result<bool> {
        if let Some(name) = drawer(line)
            && let Some(end) = boundaries.drawers.copy_at(walk.index)
        {
            let name = name.to_uppercase();
            let settings = self.setting("d", "(not \"LOGBOOK\")");
            let names = settings
                .trim_matches(['(', ')'])
                .split_whitespace()
                .map(|name| name.trim_matches('"'));
            let has_name = names
                .into_iter()
                .any(|item| item.eq_ignore_ascii_case(&name));
            if name == "PROPERTIES" {
                let properties = if leading == Some(walk.index) {
                    lines.get(walk.index + 1..end).unwrap_or_default()
                } else {
                    &[]
                };
                for line in properties {
                    if let Some((key, value)) = property(line) {
                        self.meta.insert(
                            key.to_ascii_lowercase(),
                            MetaValue::MetaString(weavon_core::shared::text_from(value)),
                        );
                    }
                }
            } else if settings == "t"
                || (settings.starts_with('(') && (settings.starts_with("(not ") != has_name))
            {
                // In Pandoc, a headline ends the contents, and the lines up to the end line are lost.
                let body = lines.get(walk.index + 1..end).unwrap_or_default();
                let body = body.split(|line| heading(line).is_some()).next();
                let contents = self.blocks(body.unwrap_or_default(), depth + 1)?;
                walk.output.push(Block::div(
                    Attr::new(
                        "",
                        vec![
                            weavon_core::shared::text_owned(name),
                            weavon_core::shared::text_from("drawer"),
                        ],
                        vec![],
                    ),
                    contents,
                ));
            }
            walk.index = end + 1;
            return Ok(true);
        }
        Ok(false)
    }

    fn fixed_lines(&self, walk: &mut SourceWalk<'_>, lines: &[&str], line: &str) -> bool {
        if fixed(line).is_some() {
            let mut text = String::new();
            while let Some(value) = lines
                .get(walk.index)
                .filter(|line| !self.is_unterminated_last_line(line))
                .and_then(|line| fixed(line))
            {
                text.push_str(value);
                text.push('\n');
                walk.index += 1;
            }
            walk.output.push(Block::code_block(
                Attr::default(),
                weavon_core::shared::text_owned(text),
            ));
            return true;
        }
        false
    }

    fn latex_block(
        &self,
        walk: &mut SourceWalk<'_>,
        lines: &[&str],
        boundaries: &Boundaries,
        line: &str,
    ) -> bool {
        if self.setting("tex", "t") != "verbatim"
            && let Some(end) = lookup_pos(&boundaries.latex, walk.index)
            && latex_env(line).is_some_and(|env| !math_environment(env))
        {
            if self.setting("tex", "t") != "nil" {
                let text = lines.at(walk.index..=end).join("\n");
                let text = text.trim_start_matches([' ', '\t']);
                walk.output.push(Block::raw_block(
                    Format::new("latex"),
                    weavon_core::shared::text_owned(weavon_data::concat2(text, "\n")),
                ));
            }
            walk.index = end + 1;
            return true;
        }
        false
    }

    fn flatten_sections(&self, output: Vec<Block>, depth: usize) -> Result<Vec<Block>> {
        let maximum = self.setting("H", "3").parse().unwrap_or(3);
        let mut blocks = output.into_iter().peekable();
        let mut flattened = Vec::new();
        while let Some(block) = blocks.next() {
            if let Block::Header(b) = &block {
                let (level, _, _) = &**b;
                if *level > maximum {
                    if let Block::Header(b) = block {
                        let (_, _, text) = *b;
                        flattened.push(Block::Para(text));
                    }
                    continue;
                }
                let can_list = *level == maximum;
                flattened.push(block);
                if can_list {
                    while blocks
                        .peek()
                        .is_some_and(|block| !matches!(block, Block::Header(_)))
                    {
                        flattened.extend(blocks.next());
                    }
                    if matches!(blocks.peek(), Some(Block::Header(b)) if b.0 > maximum) {
                        flattened.push(self.section_list(&mut blocks, maximum, depth + 1)?);
                    }
                }
            } else {
                flattened.push(block);
            }
        }
        Ok(flattened)
    }

    /// Reads the first element after a list nested in a bullet or ordered list
    /// item that two blank lines did not end. There Pandoc does not start a
    /// table. A table line starts a paragraph, and the first affiliated keyword
    /// before a table stays a raw line. Returns the index to go on from.
    fn after_nested_list(
        &mut self,
        lines: &[&str],
        mut index: usize,
        boundaries: &Boundaries,
        output: &mut Vec<Block>,
        depth: usize,
    ) -> Result<usize> {
        while lines.get(index).is_some_and(|line| line.trim().is_empty()) {
            index += 1;
        }
        let Some(&line) = lines.get(index) else {
            return Ok(index);
        };
        let table_line = |line: &str| line.trim_start().starts_with('|');
        if table_line(line) {
            let end = self.paragraph_end(lines, boundaries, index);
            let paragraph = lines.get(index..end).unwrap_or_default().join("\n");
            output.push(Block::Para(self.inlines(&paragraph, depth + 1)?));
            return Ok(end);
        }
        let mut affiliated = Affiliated::default();
        let mut end = index;
        while lines.get(end).is_some_and(|line| affiliated.read(line)) {
            end += 1;
        }
        if end > index && lines.get(end).is_some_and(|line| table_line(line)) {
            output.push(raw_org(line));
            index += 1;
        }
        Ok(index)
    }

    fn is_unterminated_include_end(&self, line: &str) -> bool {
        needs_newline_to_end_a_block(line) && self.is_unterminated_last_line(line)
    }

    fn is_unterminated_last_line(&self, line: &str) -> bool {
        self.unterminated_end_address == Some(line.as_ptr() as usize + line.len())
    }

    pub(super) fn paragraph_end(
        &self,
        lines: &[&str],
        boundaries: &Boundaries,
        start: usize,
    ) -> usize {
        let verbatim = self.setting("tex", "t") == "verbatim";
        // A LaTeX math environment is inline text: the paragraph goes on after it.
        let inline_end = |index: usize| {
            lookup_pos(&boundaries.latex, index).filter(|_| {
                !verbatim
                    && latex_env(lines.get(index).copied().unwrap_or(""))
                        .is_some_and(math_environment)
            })
        };
        let mut index = inline_end(start).unwrap_or(start) + 1;
        while let Some(line) = lines.get(index) {
            if let Some(end) = inline_end(index) {
                index = end + 1;
                continue;
            }
            if line.trim().is_empty()
                || heading(line).is_some()
                || (comment(line) && !self.is_unterminated_include_end(line))
                || line.trim_start().starts_with('|')
                || line.trim_start().starts_with("+-")
                || line.trim_start().starts_with("#+")
                || marker(line, self.enabled(Extension::FancyLists)).is_some()
                || note_definition(line).is_some()
                || fixed(line).is_some()
                || (rule(line) && !self.is_unterminated_include_end(line))
                || (drawer(line).is_some() && !self.is_unterminated_include_end(line))
                || (!verbatim && latex_env(line).is_some_and(|env| !math_environment(env)))
            {
                break;
            }
            index += 1;
        }
        index
    }
}
