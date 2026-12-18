//! Muse block helpers: white space, regions and anchor columns.

use std::collections::{BTreeMap, BTreeSet};
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText as _;

use weavon_ast::{Attr, Block, Format as RawFormat, Inline};

use super::{State, collect_delimited, joined, paragraph_end, strip_shared_margin};
use crate::CrateResult as Result;
use crate::Format;
use crate::inline::muse_literal_open;

impl State<'_> {
    /// Parses text whose line starts are the first column of a source line,
    /// so that a Muse line there can start with an anchor.
    pub(super) fn muse_text(&mut self, text: &str, depth: usize) -> Result<Vec<Inline>> {
        let outer = self.inline.anchor_depth;
        if self.open_lists == 0 {
            self.inline.anchor_depth = Some(depth);
        }
        let xs = self.inline.parse(text, depth);
        self.inline.anchor_depth = outer;
        xs
    }

    pub(super) fn muse_line(
        &mut self,
        lines: &[&str],
        mut i: usize,
        trim: &str,
        depth: usize,
        out: &mut Vec<Block>,
        last_example_close: Option<usize>,
    ) -> Result<Option<usize>> {
        let format = self.inline.format;
        if format == Format::Muse
            && let Some(region) = MuseRegion::from_open_tag(trim)
        {
            let close = region.close_tag();
            let (text, end) = collect_delimited(lines, i, "", close);
            let text = text.trim_matches('\n');
            let block = match region {
                MuseRegion::Example => Block::code_block(
                    Attr::default(),
                    weavon_core::shared::text_owned(strip_shared_margin(text)),
                ),
                MuseRegion::Verse => {
                    let mut verse = Vec::new();
                    for line in text.lines() {
                        let text = verse_line(line);
                        verse.push(self.muse_text(&text, depth + 1)?);
                    }
                    Block::LineBlock(verse)
                }
            };
            out.push(block);
            i = end.unwrap_or(lines.len());
            return Ok(Some(i));
        }
        if format == Format::Muse
            && let Some(first) = trim.strip_prefix("{{{")
            && last_example_close.is_some_and(|last| last > i || last == i && first.contains("}}}"))
        {
            let (text, end) = collect_delimited(lines, i, first, "}}}");
            if let Some(end) = end {
                out.push(Block::code_block(
                    Attr::default(),
                    weavon_core::shared::text_owned(strip_shared_margin(text.trim_matches('\n'))),
                ));
                i = end;
                if let Some((_, tail)) = lines.at(end - 1).split_once("}}}")
                    && !tail.trim().is_empty()
                {
                    i = paragraph_end(format, lines, i);
                    let text = joined(tail.trim(), lines.get(end..i).unwrap_or_default());
                    out.push(Block::Para(self.inline.parse(&text, depth)?));
                }
                return Ok(Some(i));
            }
        }
        if format == Format::Muse
            && let Some((raw_format, "")) = muse_literal_open(trim)
        {
            let (text, end) = collect_delimited(lines, i, "", "</literal>");
            out.push(Block::raw_block(
                RawFormat::new(raw_format),
                weavon_core::shared::text_from(text.trim_matches('\n')),
            ));
            i = end.unwrap_or(lines.len());
            return Ok(Some(i));
        }
        if format == Format::Muse && lines[i].starts_with("> ") {
            let mut verse = Vec::new();
            while let Some(text) = lines.get(i).and_then(|line| line.strip_prefix("> ")) {
                let text = verse_line(text);
                verse.push(self.inline.parse(&text, depth)?);
                i += 1;
            }
            out.push(Block::LineBlock(verse));
            return Ok(Some(i));
        }
        Ok(None)
    }
}

pub(super) enum MuseRegion {
    Example,
    Verse,
}

impl MuseRegion {
    pub(super) fn from_open_tag(tag: &str) -> Option<Self> {
        match tag {
            "<example>" => Some(Self::Example),
            "<verse>" => Some(Self::Verse),
            _ => None,
        }
    }

    pub(super) fn close_tag(&self) -> &'static str {
        match self {
            Self::Example => "</example>",
            Self::Verse => "</verse>",
        }
    }
}

/// Muse white space in a line: a space, a tab or a carriage return.
const MUSE_BLANK: [char; 3] = [' ', '\t', '\r'];

/// Trims a line. Muse white space is `MUSE_BLANK`.
pub(super) fn trim_line(format: Format, line: &str) -> &str {
    if format == Format::Muse {
        line.trim_matches(MUSE_BLANK)
    } else {
        line.trim()
    }
}

/// Trims the start of a line in the same way as `trim_line`.
pub(super) fn trim_line_start(format: Format, line: &str) -> &str {
    if format == Format::Muse {
        line.trim_start_matches(MUSE_BLANK)
    } else {
        line.trim_start()
    }
}

/// Trims a paragraph line. A Muse line with leading white space keeps one
/// space, so an anchor can start only in the first column of a source line.
pub(super) fn muse_indent_mark(format: Format, line: &str) -> &str {
    let text = trim_line(format, line);
    let indent = line.len() - trim_line_start(format, line).len();
    if format == Format::Muse && indent > 0 && !text.is_empty() {
        weavon_core::shared::str_from(line, indent - 1).trim_end_matches(MUSE_BLANK)
    } else {
        text
    }
}

pub(super) fn verse_line(line: &str) -> String {
    let body = line.trim_start_matches(' ');
    weavon_data::concat2(&("\u{a0}".repeat(line.len() - body.len())), body)
}

/// A Muse region whose text the reader reads as blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum BlockRegion {
    Quote,
    Center,
    Right,
    Div,
}

impl BlockRegion {
    const NAMES: [(Self, &'static str); 4] = [
        (Self::Quote, "quote"),
        (Self::Center, "center"),
        (Self::Right, "right"),
        (Self::Div, "div"),
    ];

    /// Adds the blocks of the region to `out`.
    pub(super) fn close(self, attr: Attr, blocks: Vec<Block>, out: &mut Vec<Block>) {
        match self {
            Self::Quote => out.push(Block::BlockQuote(blocks)),
            Self::Div => out.push(Block::div(attr, blocks)),
            Self::Center | Self::Right => out.extend(blocks),
        }
    }
}

/// Splits a region tag line into its indent and its tag. White space may
/// follow the tag.
fn region_tag(line: &str) -> (usize, &str) {
    let body = line.trim_start_matches([' ', '\t']);
    (line.len() - body.len(), body.trim_end())
}

/// Reads the open tag of a region: the region, the attributes of a div,
/// and the indent of the tag.
pub(super) fn region_open(line: &str) -> Option<(BlockRegion, Attr, usize)> {
    let (indent, tag) = region_tag(line);
    let tag = tag.strip_prefix('<')?.strip_suffix('>')?;
    if let Some(&(region, _)) = BlockRegion::NAMES.iter().find(|(_, name)| *name == tag) {
        return Some((region, Attr::default(), indent));
    }
    Some((
        BlockRegion::Div,
        div_attributes(tag.strip_prefix("div")?)?,
        indent,
    ))
}

/// Reads the attributes of a div tag. Each attribute is white space, a
/// name, and a value in double quotes. The first `id` and the first `class`
/// count.
fn div_attributes(mut rest: &str) -> Option<Attr> {
    let mut attr = Attr::default();
    let (mut id, mut class) = (false, false);
    while !rest.is_empty() {
        let attribute = rest.trim_start_matches([' ', '\t']);
        if attribute.len() == rest.len() {
            return None;
        }
        let (key, value) = attribute.split_once("=\"")?;
        if key.is_empty() || key.contains(|c: char| c.is_whitespace() || c == '"') {
            return None;
        }
        let (value, tail) = value.split_once('"')?;
        match key {
            "id" if !id => {
                id = true;
                attr.id = value.into_text();
            }
            "class" if !class => {
                class = true;
                attr.classes = value.split_whitespace().map(Into::into).collect();
            }
            "id" | "class" => {}
            _ => attr.attributes.push((key.into_text(), value.into_text())),
        }
        rest = tail;
    }
    Some(attr)
}

/// Reads the close tag of a region: the region and the indent of the tag.
pub(super) fn region_close(line: &str) -> Option<(BlockRegion, usize)> {
    let (indent, tag) = region_tag(line);
    let name = tag.strip_prefix("</")?.strip_suffix('>')?;
    BlockRegion::NAMES
        .iter()
        .find(|(_, other)| *other == name)
        .map(|&(region, _)| (region, indent))
}

/// Returns `true` for the open or close tag of a region.
pub(super) fn region_line(line: &str) -> bool {
    region_open(line).is_some() || region_close(line).is_some()
}

/// Returns the line of the close tag of each region open tag in `lines`.
/// As in Pandoc, a region closes at the first close tag of its kind with
/// the same indent that no inner region takes. A region without such a tag
/// is text. The lines are read from the end, so each inner region is
/// matched before the regions around it.
pub(super) fn match_regions(lines: &[&str]) -> Vec<Option<usize>> {
    let raw = raw_lines(lines);
    let mut matched = vec![None; lines.len()];
    let mut visible = BTreeSet::new();
    let mut by_tag: BTreeMap<(BlockRegion, usize), BTreeSet<usize>> = BTreeMap::new();
    for index in (0..lines.len()).rev().filter(|&index| !raw.copy_at(index)) {
        if let Some(tag) = region_close(lines.copy_at(index)) {
            visible.insert(index);
            by_tag.entry(tag).or_default().insert(index);
        } else if let Some((region, _, indent)) = region_open(lines[index])
            && let Some(&close) = by_tag.get(&(region, indent)).and_then(BTreeSet::first)
        {
            *matched.at_mut(index) = Some(close);
            let inside: Vec<usize> = visible.range(index..=close).copied().collect();
            for line in inside {
                visible.remove(&line);
                if let Some(tag) = region_close(lines.copy_at(line))
                    && let Some(set) = by_tag.get_mut(&tag)
                {
                    set.remove(&line);
                }
            }
        }
    }
    matched
}

/// Marks each line inside a region whose text is not read as blocks: an
/// example, a verse, a literal, a comment or a comment line.
fn raw_lines(lines: &[&str]) -> Vec<bool> {
    let last_brace_close = last_brace_close(lines);
    let mut raw = vec![false; lines.len()];
    let mut index = 0;
    while index < lines.len() {
        let end = if lines[index].trim() == "<verse>" {
            Some(
                (index + 1..lines.len())
                    .find(|&next| lines[next].contains("</verse>"))
                    .unwrap_or(lines.len() - 1),
            )
        } else {
            raw_region_end(lines, index, last_brace_close)
        };
        match end {
            Some(end) => {
                raw.at_mut(index..=end).fill(true);
                index = end + 1;
            }
            None => index += 1,
        }
    }
    raw
}

/// Returns the index of the last line with `}}}`.
pub(super) fn last_brace_close(lines: &[&str]) -> Option<usize> {
    lines.iter().rposition(|line| line.contains("}}}"))
}

/// Returns the text after the open tag and the close tag of the region at
/// `index` whose text the block reader does not read as markup: an example,
/// a literal, a comment or a comment line.
pub(super) fn raw_open<'a>(
    lines: &[&'a str],
    index: usize,
    last_brace_close: Option<usize>,
) -> Option<(&'a str, &'static str)> {
    let line = lines.copy_at(index);
    let trim = line.trim();
    Some(if line.starts_with("; ") {
        ("", "")
    } else if trim == "<example>" {
        ("", "</example>")
    } else if let Some(rest) = trim.strip_prefix("<comment>") {
        (rest, "</comment>")
    } else if let Some(rest) = trim.strip_prefix("{{{")
        && last_brace_close
            .is_some_and(|last| last > index || last == index && rest.contains("}}}"))
    {
        (rest, "}}}")
    } else if crate::inline::muse_literal_open(trim).is_some_and(|(_, rest)| rest.is_empty()) {
        ("", "</literal>")
    } else {
        return None;
    })
}

/// Returns the last line of the region that [`raw_open`] finds at `index`.
pub(super) fn raw_region_end(
    lines: &[&str],
    index: usize,
    last_brace_close: Option<usize>,
) -> Option<usize> {
    let (rest, close) = raw_open(lines, index, last_brace_close)?;
    if close.is_empty() || rest.contains(close) {
        return Some(index);
    }
    let last = lines.len() - 1;
    Some(
        (index + 1..=last)
            .find(|&next| lines.at(next).contains(close))
            .unwrap_or(last),
    )
}
