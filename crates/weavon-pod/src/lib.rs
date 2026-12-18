//! Perl Plain Old Documentation (POD) reader.

#![cfg_attr(not(test), deny(clippy::disallowed_methods))]
#![forbid(unsafe_code)]

use weavon_ast::slicing::EditExt as _;
use weavon_core::shared::IntoText as _;

mod inlines;

use std::collections::BTreeMap;
use std::sync::Arc;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::walk::{query_blocks, walk_inlines_mut};
use weavon_ast::{Attr, Block, Format, Inline, ListAttributes, Pandoc};
use weavon_core::shared::{
    IdentifierSet, auto_identifier, show_char as quoted_character, stringify,
};
use weavon_core::{
    Context, Error, Extensions, FormatId, Reader, ReaderOptions, Result, Sources, Writer,
};

const HORIZONTAL_SPACE: [char; 2] = [' ', '\t'];
const POD_SPACE: [char; 3] = [' ', '\t', '\n'];

/// Returns the reader for a supported format.
pub fn reader(format: &str) -> Option<Reader> {
    (format == FormatId::Pod).then(|| Reader::Text(Arc::new(read)))
}

/// Returns the writer for a supported format.
pub fn writer(_format: &str) -> Option<Writer> {
    None
}

fn read(sources: &Sources, options: &ReaderOptions, context: &mut Context) -> Result<Pandoc> {
    let mut remaining = context.limits.max_input_size;
    let mut input = String::new();
    let mut names = Vec::new();
    for source in &sources.0 {
        let size = source.text.len() as u64 + u64::from(!source.text.ends_with('\n')) + 1;
        remaining = remaining.checked_sub(size).ok_or_else(|| {
            Error::App(weavon_core::shared::text_from(
                "the POD document exceeds the input size limit",
            ))
        })?;
        names.push((input.len(), source.name.as_str()));
        let text = source.text.strip_prefix('\u{feff}').unwrap_or(&source.text);
        input.extend(text.chars().filter(|&ch| ch != '\r'));
        if !input.ends_with('\n') {
            input.push('\n');
        }
        input.push('\n');
    }
    let parser = Parser {
        input: &input,
        names,
        lines: input.lines().collect(),
        pos: 0,
        active: false,
        frames: vec![Frame::new(Region::Document)],
        limit: context.limits.max_nesting_depth,
        extensions: options.extensions,
        heading_ids: context.compat_mode().is_native().then(IdentifierSet::new),
    };
    let mut blocks = parser.parse()?;
    resolve_section_links(&mut blocks, context.compat_mode().is_native());
    Ok(Pandoc {
        blocks,
        ..Pandoc::default()
    })
}

fn resolve_section_links(blocks: &mut Vec<Block>, native: bool) {
    let mut ids = BTreeMap::new();
    if native {
        query_blocks(blocks, |block| {
            if let Block::Header(header) = block {
                ids.entry(stringify(&header.2))
                    .or_insert_with(|| header.1.id.clone());
            }
        });
    }
    walk_inlines_mut(blocks, |inline| {
        if let Inline::Link(link) = inline
            && link.2.url.starts_with('#')
            && let Some(index) = link
                .0
                .attributes
                .iter()
                .position(|(key, _)| key == "section")
        {
            let (_, section) = link.0.attributes.remove_at(index);
            if let Some(id) = ids.get(&section) {
                link.2.url = weavon_ast::join_text!("#", id).into_text();
            }
        }
    });
}

fn class(name: &str) -> Attr {
    Attr::new("", vec![weavon_core::shared::text_from(name)], Vec::new())
}

fn depth_error() -> Error {
    Error::App(weavon_core::shared::text_from(
        "the POD document is nested too deeply",
    ))
}

#[derive(PartialEq)]
enum Region<'a> {
    Document,
    List,
    Div(&'a str),
}

struct Item {
    term: Vec<Inline>,
    marker: Marker,
    blocks: Vec<Block>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Marker {
    Empty,
    Bullet,
    Number,
    One,
    Term,
}

struct Frame<'a> {
    region: Region<'a>,
    blocks: Vec<Block>,
    items: Vec<Item>,
}

impl<'a> Frame<'a> {
    fn new(region: Region<'a>) -> Self {
        Self {
            region,
            blocks: Vec::new(),
            items: Vec::new(),
        }
    }

    fn blocks(&mut self) -> &mut Vec<Block> {
        self.items
            .last_mut()
            .map_or(&mut self.blocks, |item| &mut item.blocks)
    }

    fn into_block(self) -> Block {
        match self.region {
            Region::Div(format) => Block::div(
                class(format.strip_prefix(':').unwrap_or(format)),
                self.blocks,
            ),
            Region::List if !self.items.is_empty() => list(self.items),
            _ => Block::BlockQuote(self.blocks),
        }
    }
}

fn list(items: Vec<Item>) -> Block {
    if items
        .iter()
        .all(|item| matches!(item.marker, Marker::Empty | Marker::Bullet))
    {
        return Block::BulletList(items.into_iter().map(|item| item.blocks).collect());
    }
    if items.first().is_some_and(|item| item.marker == Marker::One)
        && items
            .iter()
            .all(|item| matches!(item.marker, Marker::One | Marker::Number))
    {
        return Block::ordered_list(
            ListAttributes::default(),
            items.into_iter().map(|item| item.blocks).collect(),
        );
    }
    Block::DefinitionList(
        items
            .into_iter()
            .map(|mut item| {
                if item.marker == Marker::Empty
                    && matches!(item.blocks.first(), Some(Block::Para(_)))
                    && let Block::Para(parts) = item.blocks.remove(0)
                {
                    item.term = parts;
                }
                (
                    vec![Inline::span(Attr::default(), item.term)],
                    vec![item.blocks],
                )
            })
            .collect(),
    )
}

struct Parser<'a> {
    input: &'a str,
    names: Vec<(usize, &'a str)>,
    lines: Vec<&'a str>,
    pos: usize,
    active: bool,
    frames: Vec<Frame<'a>>,
    limit: usize,
    extensions: Extensions,
    heading_ids: Option<IdentifierSet>,
}

impl<'a> Parser<'a> {
    fn parse(mut self) -> Result<Vec<Block>> {
        while let Some(&line) = self.lines.get(self.pos) {
            let initial = line.strip_prefix('=').and_then(|tail| tail.chars().next());
            if initial.is_some_and(|ch| ch.is_ascii_alphabetic()) {
                self.active = true;
                self.command(line)?;
            } else if initial.is_some_and(char::is_alphabetic) {
                return Err(self.unexpected(self.pos, 1, Some("Pod command")));
            } else if !self.active || blank(line) {
                self.pos += 1;
            } else if line.starts_with([' ', '\t']) {
                let block = self.verbatim();
                self.block(block);
            } else {
                let start = self.pos;
                let text = self.paragraph();
                let mut parts = self.inline(text.trim_end_matches(POD_SPACE), false, start, 0)?;
                if matches!(parts.last(), Some(Inline::Space)) {
                    parts.pop();
                }
                if matches!(parts.first(), Some(Inline::Space)) {
                    parts.remove(0);
                }
                self.block(Block::Para(parts));
            }
        }
        if self.frames.len() > 1 {
            return Err(self.diagnostic(self.pos, 0, "end of input", Some("Pod paragraph")));
        }
        Ok(self
            .frames
            .pop()
            .map_or_else(Vec::new, |frame| frame.blocks))
    }

    fn block(&mut self, block: Block) {
        if let Some(frame) = self.frames.last_mut() {
            frame.blocks().push(block);
        }
    }

    fn enter(&mut self, region: Region<'a>) -> Result<()> {
        if self.frames.len() > self.limit {
            return Err(depth_error());
        }
        self.frames.push(Frame::new(region));
        Ok(())
    }

    fn leave(&mut self) {
        if let Some(frame) = self.frames.pop() {
            self.block(frame.into_block());
        }
    }

    fn paragraph(&mut self) -> String {
        let start = self.pos;
        while self.lines.get(self.pos).is_some_and(|line| !blank(line)) {
            self.pos += 1;
        }
        self.lines
            .get(start..self.pos)
            .unwrap_or_default()
            .join("\n")
    }

    fn verbatim(&mut self) -> Block {
        let mut text = String::new();
        loop {
            while let Some(&line) = self.lines.get(self.pos).filter(|line| !blank(line)) {
                text.push_str(line);
                text.push('\n');
                self.pos += 1;
            }
            let start = self.pos;
            self.skip_blank();
            if !self
                .lines
                .get(self.pos)
                .is_some_and(|line| line.starts_with([' ', '\t']))
            {
                break;
            }
            for _ in start..self.pos {
                text.push('\n');
            }
        }
        Block::code_block(Attr::default(), weavon_core::shared::text_owned(text))
    }

    fn skip_blank(&mut self) {
        while self.lines.get(self.pos).is_some_and(|line| blank(line)) {
            self.pos += 1;
        }
    }

    fn command(&mut self, line: &'a str) -> Result<()> {
        let (command, tail) = weavon_core::shared::str_from(line, 1)
            .split_once(HORIZONTAL_SPACE)
            .unwrap_or((weavon_core::shared::str_from(line, 1), ""));
        weavon_ast::match_name! { command,
            "pod" | "encoding" | "cut" => {
                self.active = command != "cut";
                self.paragraph();
            },
            "head1" | "head2" | "head3" | "head4" | "head5" | "head6" => {
                let level = i64::from(command.as_bytes().get(4).copied().unwrap_or(0) - b'0');
                let tail = tail.trim_start_matches(HORIZONTAL_SPACE);
                let (text, row, offset, leading_space) = if tail.is_empty() {
                    self.pos += 1;
                    let blank_line = self.lines.get(self.pos).is_some_and(|line| blank(line));
                    if blank_line {
                        self.pos += 1;
                    }
                    let row = self.pos;
                    (self.paragraph(), row, 0, blank_line)
                } else {
                    let row = self.pos;
                    let offset = line.len() - tail.len();
                    let paragraph = self.paragraph();
                    (
                        weavon_core::shared::str_from(&paragraph, offset).into(),
                        row,
                        offset,
                        false,
                    )
                };
                let mut parts = self.inline(text.trim_end_matches('\n'), false, row, offset)?;
                if (leading_space || text.is_empty())
                    && !matches!(parts.first(), Some(Inline::Space))
                {
                    parts.insert(0, Inline::Space);
                }
                let mut attr = Attr::default();
                if let Some(ids) = &mut self.heading_ids {
                    let id = auto_identifier(&parts, self.extensions);
                    if !id.is_empty() {
                        attr.id = ids.unique(&id);
                    }
                }
                self.block(Block::header(level, attr, parts));
            },
            "over" => {
                self.end_command_line()?;
                self.enter(Region::List)?;
            },
            "item" => self.item(line, tail)?,
            "back" => {
                if !matches!(
                    self.frames.last().map(|frame| &frame.region),
                    Some(Region::List)
                ) {
                    return Err(self.diagnostic(self.pos, 5, "\"back\"", Some("Pod paragraph")));
                }
                self.end_command_line()?;
                self.leave();
            },
            "begin" => self.begin(line, tail)?,
            "for" => self.for_block(line, tail)?,
            "end" => {
                if let Some(Frame {
                    region: Region::Div(format),
                    ..
                }) = self.frames.last()
                {
                    self.check_end_format(line, tail, format)?;
                    self.end_command_line()?;
                    self.leave();
                } else {
                    return Err(self.diagnostic(self.pos, 4, "\"end\"", Some("Pod paragraph")));
                }
            },
            _ => return Err(self.unknown_command(command)),
        }
        Ok(())
    }

    fn end_command_line(&mut self) -> Result<()> {
        self.pos += 1;
        if self.lines.get(self.pos).is_some_and(|line| !blank(line)) {
            return Err(self.unexpected(self.pos, 0, None));
        }
        Ok(())
    }

    fn item(&mut self, line: &str, tail: &str) -> Result<()> {
        let start = self.pos;
        let Some(frame) = self.frames.last() else {
            return Err(depth_error());
        };
        if frame.region != Region::List {
            return Err(self.diagnostic(start, 5, "\"item\"", Some("Pod paragraph")));
        }
        if !frame.blocks.is_empty() {
            return Err(self.unexpected(start, 1, None));
        }
        let paragraph = self.paragraph();
        let rest = weavon_core::shared::str_from(&paragraph, command_length(line, tail));
        let raw = rest.trim_start_matches(POD_SPACE);
        let offset = paragraph.len() - raw.len();
        let raw = raw.trim_end_matches(POD_SPACE);
        let digits = raw.strip_suffix('.').unwrap_or(raw);
        let marker = match raw {
            "" => Marker::Empty,
            "*" => Marker::Bullet,
            "1" | "1." => Marker::One,
            _ if !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()) => {
                Marker::Number
            }
            _ => Marker::Term,
        };
        let term = self.inline(raw, true, start, offset)?;
        if let Some(frame) = self.frames.last_mut() {
            frame.items.push(Item {
                term,
                marker,
                blocks: Vec::new(),
            });
        }
        Ok(())
    }

    fn begin(&mut self, line: &str, tail: &'a str) -> Result<()> {
        let format = self.read_format(line, tail)?;
        self.end_command_line()?;
        self.skip_blank();
        if format.starts_with(':') {
            return self.enter(Region::Div(format));
        }
        let start = self.pos;
        while let Some(&line) = self.lines.get(self.pos) {
            if let Some(tail) = line.strip_prefix("=end") {
                let tail = tail
                    .strip_prefix(HORIZONTAL_SPACE)
                    .ok_or_else(|| self.unexpected(self.pos, "=end".len(), None))?;
                self.check_end_format(line, tail, format)?;
                let mut raw = self
                    .lines
                    .get(start..self.pos)
                    .unwrap_or_default()
                    .join("\n");
                if start < self.pos {
                    raw.push('\n');
                }
                self.end_command_line()?;
                self.block(Block::raw_block(
                    Format::new(format),
                    weavon_core::shared::text_owned(raw),
                ));
                return Ok(());
            }
            self.pos += 1;
        }
        Err(self.diagnostic(self.pos, 0, "end of input", None))
    }

    fn for_block(&mut self, line: &str, tail: &str) -> Result<()> {
        let start = self.pos;
        let format = self.read_format(line, tail)?;
        let column = line.len() - tail.trim_start_matches(HORIZONTAL_SPACE).len() + format.len();
        let paragraph = self.paragraph();
        let raw = weavon_core::shared::str_from(&paragraph, column);
        if let Some(name) = format.strip_prefix(':') {
            let text = raw.trim_start_matches(POD_SPACE);
            let offset = paragraph.len() - text.len();
            let text = text.trim_end_matches(POD_SPACE);
            if text.is_empty() {
                return Err(self.unexpected(start, column, None));
            }
            if self.frames.len() > self.limit {
                return Err(depth_error());
            }
            let parts = self.inline(text, true, start, offset)?;
            self.block(Block::div(class(name), vec![Block::Para(parts)]));
        } else {
            self.block(Block::raw_block(
                Format::new(format),
                weavon_core::shared::text_owned(weavon_ast::join_text!(raw, "\n")),
            ));
        }
        Ok(())
    }

    fn read_format<'b>(&self, line: &str, tail: &'b str) -> Result<&'b str> {
        let tail = tail.trim_start_matches(HORIZONTAL_SPACE);
        let name = tail.strip_prefix(':').unwrap_or(tail);
        let length = name
            .find(|ch: char| !(ch.is_alphanumeric() || matches!(ch, '-' | '_')))
            .unwrap_or(name.len());
        if length == 0 {
            return Err(self.unexpected(self.pos, line.len() - name.len(), None));
        }
        Ok(weavon_core::shared::str_to(
            tail,
            tail.len() - name.len() + length,
        ))
    }

    fn check_end_format(&self, line: &str, tail: &str, format: &str) -> Result<()> {
        if let Some(rest) = tail.strip_prefix(format) {
            let rest = rest.trim_start_matches(HORIZONTAL_SPACE);
            if rest.is_empty() {
                return Ok(());
            }
            return Err(self.unexpected(self.pos, line.len() - rest.len(), None));
        }
        let common = common_prefix_length(tail, format);
        Err(self.unexpected(self.pos, line.len() - tail.len() + common, None))
    }

    fn inline(
        &self,
        text: &str,
        extra_depth: bool,
        row: usize,
        offset: usize,
    ) -> Result<Vec<Inline>> {
        let limit = self
            .limit
            .saturating_sub(self.frames.len() - 1 + usize::from(extra_depth));
        inlines::parse(text, limit, self.extensions).map_err(|error| match error {
            inlines::InlineError::Unclosed => {
                self.diagnostic(self.pos + 1, 0, "'\\n'", Some("Pod paragraph"))
            }
            inlines::InlineError::UrlSpace(pos) => {
                let before = weavon_core::shared::str_to(text, pos);
                let (line, column) =
                    before
                        .rsplit_once('\n')
                        .map_or((row, offset + pos), |(pre, tail)| {
                            (
                                row + pre.bytes().filter(|&byte| byte == b'\n').count() + 1,
                                tail.len(),
                            )
                        });
                self.unexpected(
                    line,
                    column,
                    (offset == 0 || line != row).then_some("Pod paragraph"),
                )
            }
            inlines::InlineError::Parse(error) => error,
        })
    }

    fn unknown_command(&self, command: &str) -> Error {
        let commands = [
            "pod", "encoding", "cut", "head1", "head2", "head3", "head4", "head5", "head6", "over",
            "item", "back", "begin", "for", "end",
        ];
        let longest = commands
            .into_iter()
            .map(|known| common_prefix_length(known, command))
            .max()
            .unwrap_or(0);
        self.unexpected(
            self.pos,
            1 + longest,
            (longest == 0).then_some("Pod command"),
        )
    }

    fn unexpected(&self, line: usize, offset: usize, expected: Option<&str>) -> Error {
        let text = self.lines.get(line).copied().unwrap_or("");
        let character = weavon_core::shared::str_from(text, floor_char_boundary(text, offset))
            .chars()
            .next()
            .unwrap_or('\n');
        self.diagnostic(line, offset, &quoted_character(character), expected)
    }

    fn diagnostic(
        &self,
        line: usize,
        offset: usize,
        unexpected: &str,
        expected: Option<&str>,
    ) -> Error {
        let text = self.lines.get(line).copied().unwrap_or("");
        let offset = floor_char_boundary(text, offset);
        let column = weavon_core::shared::str_to(text, offset).chars().count() + 1;
        let start = self
            .lines
            .iter()
            .take(line)
            .map(|line| line.len() + 1)
            .sum::<usize>()
            .min(self.input.len());
        let source = self
            .names
            .partition_point(|(position, _)| *position <= start);
        let (source_start, name) = source
            .checked_sub(1)
            .map_or((0, ""), |i| self.names.copy_at(i));
        let row = line + 1
            - weavon_core::shared::str_to(self.input, source_start)
                .bytes()
                .filter(|&byte| byte == b'\n')
                .count();
        let name = if name.is_empty() {
            String::new()
        } else {
            format!("{name:?} ")
        };
        let mut message =
            format!("Error at {name}(line {row}, column {column}):\nunexpected {unexpected}");
        if let Some(expected) = expected {
            message.push_str("\nexpecting ");
            message.push_str(expected);
        }
        message.push_str(&format!("\n{text}\n{:>column$}", "^"));
        Error::Parse(weavon_core::shared::text_owned(message))
    }
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn command_length(line: &str, tail: &str) -> usize {
    line.len() - tail.len()
}

fn common_prefix_length(left: &str, right: &str) -> usize {
    left.bytes()
        .zip(right.bytes())
        .take_while(|(a, b)| a == b)
        .count()
}

fn blank(line: &str) -> bool {
    line.bytes().all(|byte| matches!(byte, b' ' | b'\t'))
}

#[cfg(test)]
mod tests {

    use super::*;

    fn pod(input: &str, depth: usize) -> Result<Pandoc> {
        let mut context = Context::pure();
        context.limits.max_nesting_depth = depth;
        read(
            &Sources::from_text(input),
            &ReaderOptions::default(),
            &mut context,
        )
    }

    #[test]
    fn native_heading_ids_match_section_links() -> Result<()> {
        let input = Sources::from_text(
            "=pod\n\nL<gauge instructions|/Using the C<dial>>\n\n=head1 Using the C<dial>\n\n=head1 Using the C<dial>\n",
        );
        let mut context = Context::pure();
        context.set_compat_mode(weavon_core::CompatMode::Native);
        let doc = read(&input, &ReaderOptions::default(), &mut context)?;
        let [
            Block::Para(inlines),
            Block::Header(first),
            Block::Header(second),
        ] = doc.blocks.as_slice()
        else {
            panic!("Expected a link followed by two headings");
        };
        assert!(matches!(inlines.as_slice(), [Inline::Link(link)]
            if link.2.url == "#using-the-dial"));
        assert_eq!(first.1.id, "using-the-dial");
        assert_eq!(second.1.id, "using-the-dial-1");
        Ok(())
    }

    #[test]
    fn section_links_find_the_heading_with_the_same_text() -> Result<()> {
        let input = Sources::from_text(
            "=pod\n\nL</Setup?> and L<text|/\"Setup!\">\n\n=head1 Setup!\n\n=head1 Setup?\n",
        );
        let links = |doc: &Pandoc| -> Vec<(String, usize)> {
            let Some(Block::Para(inlines)) = doc.blocks.first() else {
                panic!("Missing the paragraph with the links");
            };
            inlines
                .iter()
                .filter_map(|inline| match inline {
                    Inline::Link(link) => Some((link.2.url.to_string(), link.0.attributes.len())),
                    _ => None,
                })
                .collect()
        };
        let mut context = Context::pure();
        context.set_compat_mode(weavon_core::CompatMode::Native);
        let doc = read(&input, &ReaderOptions::default(), &mut context)?;
        let [_, Block::Header(first), Block::Header(second)] = doc.blocks.as_slice() else {
            panic!("Expected a paragraph followed by two headings");
        };
        assert_eq!(
            (first.1.id.as_str(), second.1.id.as_str()),
            ("setup", "setup-1")
        );
        assert_eq!(
            links(&doc),
            [("#setup-1".to_owned(), 0), ("#setup".to_owned(), 0)]
        );
        let doc = read(&input, &ReaderOptions::default(), &mut Context::pure())?;
        assert_eq!(
            links(&doc),
            [("#setup".to_owned(), 0), ("#setup".to_owned(), 0)]
        );
        Ok(())
    }

    #[test]
    fn keeps_nested_codes_and_literal_angles() {
        let doc = pod("=pod\n\nB<< I<word> and <x> >>", 2).unwrap();
        assert_eq!(
            doc.blocks,
            vec![Block::Para(vec![Inline::Strong(vec![
                Inline::Emph(vec![Inline::Str("word".into())]),
                Inline::Space,
                Inline::Str("and".into()),
                Inline::Space,
                Inline::Str("<x>".into()),
            ])])]
        );
    }

    #[test]
    fn treats_equals_without_a_letter_as_text() {
        let doc = pod(
            "=pod\n\n= foo\n\n=1x\n\n=\n\n=_x\n\n=cut\n\n= not pod\n\n==x\n\n=1x\n\n=\n\n=_x\n",
            128,
        )
        .unwrap();
        assert_eq!(
            doc.blocks,
            vec![
                Block::Para(vec![
                    Inline::Str("=".into()),
                    Inline::Space,
                    Inline::Str("foo".into())
                ]),
                Block::Para(vec![Inline::Str("=1x".into())]),
                Block::Para(vec![Inline::Str("=".into())]),
                Block::Para(vec![Inline::Str("=_x".into())]),
            ]
        );
    }

    #[test]
    fn classifies_item_markers_without_converting_numbers() {
        for marker in ["+2", "7..", "2\u{a0}"] {
            let input = format!("=over\n\n=item 1\n\nx\n\n=item {marker}\n\ny\n\n=back\n");
            let doc = pod(&input, 128).unwrap();
            assert!(
                matches!(&doc.blocks[..], [Block::DefinitionList(_)]),
                "{marker}: {:?}",
                doc.blocks
            );
        }
        for marker in ["99999999999999999999", "02", "2."] {
            let input = format!("=over\n\n=item 1\n\nx\n\n=item {marker}\n\ny\n\n=back\n");
            let doc = pod(&input, 128).unwrap();
            assert!(
                matches!(&doc.blocks[..], [Block::OrderedList(_)]),
                "{marker}: {:?}",
                doc.blocks
            );
        }
    }

    #[test]
    fn resolves_entities_from_parsed_content() {
        for (input, expected) in [
            ("E< lt >", "<"),
            ("E<I<lt>>", "<"),
            ("E<< foo >>", "E<foo>"),
            ("E<foo  bar>", "E<foo bar>"),
            ("E<B<x>>", "E<x>"),
            ("E<lt >", "E<lt >"),
            ("E<0>", "\u{fffd}"),
            ("E<00>", "\u{fffd}"),
            ("E<0x0>", "\u{fffd}"),
            ("E<0x00>", "\u{fffd}"),
        ] {
            let doc = pod(&format!("=pod\n\n{input}\n"), 128).unwrap();
            assert_eq!(
                doc.blocks,
                vec![Block::Para(vec![Inline::Str(expected.into())])],
                "{input}"
            );
        }
    }

    #[test]
    fn reports_unknown_codes_before_unclosed_delimiters() {
        for input in ["Y<bar", "B<Y<bar", "Y<Q<bar>>"] {
            assert_parse_error(
                &format!("=pod\n\n{input}\n"),
                "unknown Pod formatting code Y",
            );
        }
    }

    #[test]
    fn reports_bare_end_in_raw_block() {
        assert_parse_error(
            "=begin html\n\nx\n\n=end\n",
            "Error at (line 5, column 5):\nunexpected '\\n'\n=end\n    ^",
        );
    }

    #[test]
    fn reports_the_first_mismatched_character_in_end_format() {
        assert_parse_error(
            "=begin :note\n\nx\n\n=end :other\n",
            "Error at (line 5, column 7):\nunexpected 'o'\n=end :other\n      ^",
        );
        assert_parse_error(
            "=begin :note\n\nx\n\n=end :note extra\n",
            "Error at (line 5, column 12):\nunexpected 'e'\n=end :note extra\n           ^",
        );
    }

    #[test]
    fn preserves_non_ascii_whitespace_and_escapes_error_characters() {
        let doc = pod("=pod\n\nx\u{a0}\u{3000}\n", 128).unwrap();
        assert_eq!(
            doc.blocks,
            vec![Block::Para(vec![Inline::Str("x\u{a0}\u{3000}".into())])]
        );
        let doc = pod("=head1 \u{a0}Title\n\n=for html\u{a0} x\n", 128).unwrap();
        assert_eq!(
            doc.blocks,
            vec![
                Block::header(1, Attr::default(), vec![Inline::Str("\u{a0}Title".into())]),
                Block::raw_block(Format::new("html"), "\u{a0} x\n".into()),
            ]
        );
        assert_parse_error(
            "=head1\u{a0}Title\n",
            "Error at (line 1, column 7):\nunexpected '\\160'\n=head1\u{a0}Title\n      ^",
        );
        assert_parse_error(
            "=pod\n\n=éx\n",
            "Error at (line 3, column 2):\nunexpected '\\233'\nexpecting Pod command\n=éx\n ^",
        );
    }

    fn assert_parse_error(input: &str, expected: &str) {
        let error = pod(input, 128).unwrap_err();
        assert_eq!(error.exit_code(), 64);
        assert_eq!(error.to_string(), expected);
    }

    #[test]
    fn rejects_spaces_in_url_targets() {
        for (link, column) in [
            ("L<https://example.org/a b>", 24),
            ("L<text|https://example.org/a b>", 29),
        ] {
            assert_parse_error(
                &format!("=pod\n\n{link}\n\n=cut\n"),
                &format!(
                    "Error at (line 3, column {column}):\nunexpected ' '\nexpecting Pod paragraph\n{link}\n{:>column$}",
                    "^",
                ),
            );
        }
    }

    #[test]
    fn rejects_unclosed_openers_in_one_scan() {
        let input = format!("=pod\n\n{}text", "B<< ".repeat(30_000));
        let error = pod(&input, 128).unwrap_err();
        assert_eq!(error.exit_code(), 64);
        assert_eq!(
            error.to_string(),
            "Error at (line 5, column 1):\nunexpected '\\n'\nexpecting Pod paragraph\n\n^"
        );
    }

    #[test]
    fn limits_input_size() {
        let mut context = Context::pure();
        context.limits.max_input_size = 32;
        let input = Sources::from_text(format!("=head1 {}", "x".repeat(32)));
        assert!(matches!(
            read(&input, &ReaderOptions::default(), &mut context),
            Err(Error::App(_))
        ));
    }

    #[test]
    fn nested_blocks_and_inlines_fit_on_a_two_mebibyte_stack() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let input = format!(
                    "{}{}word{}\n\n{}",
                    "=over\n\n".repeat(160),
                    "B<".repeat(160),
                    ">".repeat(160),
                    "=back\n\n".repeat(160),
                );
                assert!(pod(&input, 320).is_ok());
                assert!(matches!(pod(&input, 319), Err(Error::App(_))));
                let invalid = format!("{input}=over\n\n");
                assert!(matches!(pod(&invalid, 320), Err(Error::Parse(_))));
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
