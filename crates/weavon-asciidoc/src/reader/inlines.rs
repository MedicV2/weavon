use std::cmp::Reverse;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;

use crate::CrateResult as Result;
use weavon_ast::walk::{Visitor, Walkable};
use weavon_ast::{Attr, Block, Inline, Pandoc, QuoteType, Target, Text};
use weavon_core::{Extension, shared};

use super::{State, attrs};
use weavon_core::shared::ascii_words_to_inlines as plain_text;

mod macros;

use macros::MACROS;

const REFERENCE: &str = "asciidoc-reference";
const NOTE: &str = "asciidoc-note";
const DELIMITERS: &[&str] = &[
    "+++", "++", "+", "**", "*", "__", "_", "``", "`", "##", "#", "~", "^", "`\"", "`'", ">>",
];

// The scan adds offsets in descending order.
struct Positions<T>(Vec<(usize, T)>);

impl<T> Default for Positions<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> Positions<T> {
    fn push(&mut self, offset: usize, value: T) {
        self.0.push((offset, value));
    }

    fn get(&self, offset: usize) -> Option<&T> {
        let index = self
            .0
            .binary_search_by_key(&Reverse(offset), |&(offset, _)| Reverse(offset))
            .ok()?;
        Some(&self.0[index].1)
    }
}

#[derive(Default)]
struct Index {
    closing: [Positions<usize>; DELIMITERS.len()],
    brackets: Positions<usize>,
    attribute_ends: Positions<usize>,
    macros: Positions<(&'static str, usize)>,
}

impl Index {
    fn new(text: &str) -> Self {
        let mut index = Self::default();
        // Keep enough closing positions to skip matches that overlap the opener.
        let mut next = [[None; 4]; DELIMITERS.len()];
        let mut bracket_stack = Vec::new();
        let mut attribute_end = None;
        let mut macro_end = text.len();
        for (offset, ch) in text.char_indices().rev() {
            let tail = weavon_core::shared::str_from(text, offset);
            let before = weavon_core::shared::str_to(text, offset)
                .chars()
                .next_back();
            if ch == '[' || ch.is_ascii_whitespace() {
                macro_end = offset;
            }
            if let Some(name) = MACROS.iter().find(|name| tail.starts_with(**name))
                && text.as_bytes().get(macro_end) == Some(&b'[')
            {
                index.macros.push(offset, (name, macro_end));
            }
            if ch == ']' {
                bracket_stack.push(offset);
            } else if ch == '['
                && let Some(end) = bracket_stack.pop()
            {
                index.brackets.push(offset, end);
            }
            if ch == '}' {
                attribute_end = Some(offset);
            } else if ch == '{'
                && let Some(end) = attribute_end.take()
            {
                index.attribute_ends.push(offset, end);
            }
            if before != Some('\\') || weavon_core::shared::str_to(text, offset).ends_with("\\\\") {
                for (kind, delimiter) in DELIMITERS.iter().enumerate() {
                    let opener = weavon_ast::match_name! { *delimiter,
                        "`\"" => "\"`",
                        "`'" => "'`",
                        ">>" => "<<",
                        _ => delimiter,
                    };
                    if tail.starts_with(opener)
                        && let Some(end) = next
                            .copy_at(kind)
                            .iter()
                            .flatten()
                            .copied()
                            .find(|end| *end > offset + opener.len())
                    {
                        index.closing[kind].push(offset, end);
                    }
                    if !tail.starts_with(delimiter) {
                        continue;
                    }
                    let has_boundary = !weavon_core::shared::str_from(tail, delimiter.len())
                        .starts_with(char::is_alphanumeric);
                    if weavon_ast::match_name! { *delimiter,
                        "+" => before != Some('+') && has_boundary,
                        "*" | "_" | "#" | "`" => {
                            before.is_some_and(|ch| !ch.is_whitespace()) && has_boundary
                        },
                        _ => true,
                    } {
                        next[kind].rotate_right(1);
                        next[kind][0] = Some(offset);
                    }
                }
            }
        }
        index
    }
}

#[derive(Clone, Copy)]
struct Cursor<'a> {
    i: usize,
    ch: char,
    tail: &'a str,
    before: Option<char>,
}

impl State<'_> {
    pub(super) fn inlines(&mut self, text: &str, depth: usize) -> Result<Vec<Inline>> {
        self.depth(depth)?;
        let text = text.trim();
        self.inline_range(text, &Index::new(text), 0, text.len(), depth, false)
    }

    fn attribute(&self, key: &str) -> Option<&str> {
        self.attributes
            .get(key)
            .map(String::as_str)
            .or_else(|| weavon_data::cold::lookup(weavon_data::cold::ASCIIDOC_ATTRS, key))
    }

    fn inline_range(
        &mut self,
        text: &str,
        index: &Index,
        start: usize,
        end: usize,
        depth: usize,
        hard: bool,
    ) -> Result<Vec<Inline>> {
        self.depth(depth)?;
        let mut output = Vec::new();
        let mut i = start;
        while i < end {
            let tail = weavon_core::shared::str_range(text, i, end);
            let Some(ch) = tail.chars().next() else { break };
            let before = weavon_core::shared::str_range(text, start, i)
                .chars()
                .next_back();
            if tail.starts_with(" +\n") {
                output.push(Inline::LineBreak);
                i += 3;
                continue;
            }
            if tail.starts_with(" -- ") {
                for ch in "\u{2009}—\u{2009}".chars() {
                    push_char(&mut output, ch);
                }
                i += 4;
                continue;
            }
            let at = Cursor {
                i,
                ch,
                tail,
                before,
            };
            i = if let Some(next) = self.line_end(at, hard, &mut output) {
                next
            } else if let Some(next) = self.markup_at(text, index, at, end, depth, &mut output)? {
                next
            } else {
                typography_at(at, &mut output)
            };
        }
        if matches!(output.last(), Some(Inline::Space)) {
            output.pop();
        }
        Ok(output)
    }

    fn line_end(&self, at: Cursor<'_>, hard: bool, output: &mut Vec<Inline>) -> Option<usize> {
        let Cursor {
            i,
            ch,
            tail,
            before,
        } = at;
        if ch == '\n' {
            let east_asian = self
                .options
                .extensions
                .contains(Extension::EastAsianLineBreaks)
                && before.is_some_and(wide)
                && weavon_core::shared::str_from(tail, 1)
                    .chars()
                    .next()
                    .is_some_and(wide);
            if matches!(output.last(), Some(Inline::Space)) {
                output.pop();
            }
            if !east_asian || hard {
                output.push(if hard {
                    Inline::LineBreak
                } else {
                    Inline::SoftBreak
                });
            }
        } else if ch.is_ascii_whitespace() {
            if !matches!(
                output.last(),
                None | Some(Inline::Space | Inline::SoftBreak | Inline::LineBreak)
            ) {
                output.push(Inline::Space);
            }
        } else {
            return None;
        }
        Some(i + ch.len_utf8())
    }

    fn markup_at(
        &mut self,
        text: &str,
        index: &Index,
        at: Cursor<'_>,
        end: usize,
        depth: usize,
        output: &mut Vec<Inline>,
    ) -> Result<Option<usize>> {
        let Cursor {
            i,
            ch,
            tail,
            before,
        } = at;
        if ch == '\\'
            && let Some(escaped) = weavon_core::shared::str_from(tail, 1)
                .chars()
                .next()
                .filter(|ch| {
                    matches!(
                        ch,
                        '*' | '_'
                            | '#'
                            | '['
                            | ']'
                            | '{'
                            | '}'
                            | '\\'
                            | '\''
                            | '"'
                            | '`'
                            | '+'
                            | '~'
                            | '^'
                            | '|'
                    )
                })
        {
            push_char(output, escaped);
            return Ok(Some(i + escaped.len_utf8() + ch.len_utf8()));
        }
        if ch == '{'
            && let Some(close) = index.attribute_ends.get(i).filter(|close| **close < end)
            && let Some(length) = self
                .attribute(weavon_core::shared::str_range(text, i + 1, *close))
                .map(str::len)
        {
            self.charge(length as u64)?;
            let value = self
                .attribute(weavon_core::shared::str_range(text, i + 1, *close))
                .unwrap_or_default();
            for ch in value.chars() {
                if ch == ' ' {
                    output.push(Inline::Space);
                } else {
                    push_char(output, ch);
                }
            }
            return Ok(Some(close + 1));
        }
        if ch == '&'
            && let Some((entity, length)) = entity(tail)
        {
            push_char(output, entity);
            return Ok(Some(i + length));
        }
        if ch == '<'
            && let Some((url, length)) = angle_link(tail)
        {
            output.push(Inline::link(
                Attr::default(),
                vec![Inline::Str(weavon_core::shared::text_from(url))],
                Target::new(url, ""),
            ));
            return Ok(Some(i + length));
        }
        if ch == '['
            && tail.starts_with("[[")
            && let Some(close) = index
                .brackets
                .get(i)
                .or_else(|| {
                    let nested = index.brackets.get(i + 1)?;
                    weavon_core::shared::str_range(text, i, end)
                        .starts_with("[[[")
                        .then_some(nested)
                })
                .filter(|close| **close < end)
            && let Some(value) =
                weavon_core::shared::str_range(text, i + 2, *close).strip_suffix(']')
        {
            let (id, label) = value.split_once(',').unwrap_or((value, value));
            let label = self.inlines(label, depth + 1)?;
            self.define_label(id, label);
            output.push(Inline::span(Attr::new(id, vec![], vec![]), vec![]));
            return Ok(Some(close + 1));
        }
        if let Some((next, inline)) = self.inline_macro(text, index, i, end, depth)? {
            push_merged(output, inline);
            return Ok(Some(next));
        }
        if let Some((next, inline)) = self.delimited(text, index, i, end, depth, before)? {
            push_merged(output, inline);
            return Ok(Some(next));
        }
        Ok(None)
    }

    fn delimited(
        &mut self,
        text: &str,
        index: &Index,
        start: usize,
        end: usize,
        depth: usize,
        before: Option<char>,
    ) -> Result<Option<(usize, Vec<Inline>)>> {
        let style = (weavon_core::shared::str_range(text, start, end).starts_with('['))
            .then(|| index.brackets.get(start).copied())
            .flatten()
            .filter(|close| {
                close + 1 < end
                    && weavon_core::shared::str_range(text, *close + 1, end)
                        .starts_with(['#', '_', '*', '`', '~', '^'])
            });
        let i = style.map_or(start, |close| close + 1);
        for (kind, delimiter) in DELIMITERS.iter().enumerate() {
            let opener = weavon_ast::match_name! { *delimiter,
                "`\"" => "\"`",
                "`'" => "'`",
                ">>" => "<<",
                _ => delimiter,
            };
            if !weavon_core::shared::str_range(text, i, end).starts_with(opener) {
                continue;
            }
            let inner = i + opener.len();
            let Some(close) = index
                .closing
                .at(kind)
                .get(i)
                .copied()
                .filter(|close| *close > inner && *close + delimiter.len() <= end)
            else {
                continue;
            };
            let value = weavon_core::shared::str_range(text, inner, close);
            if weavon_ast::is_name!(*delimiter, "*" | "_" | "#" | "`")
                && (style.is_none() && before.is_some_and(char::is_alphanumeric)
                    || value.starts_with(char::is_whitespace)
                    || value.ends_with(char::is_whitespace))
            {
                continue;
            }
            if *delimiter == "+" {
                if before.is_some_and(|ch| ch.is_alphanumeric() || ch == '+')
                    || value.starts_with(char::is_whitespace)
                {
                    continue;
                }
                let after_run = value.trim_start_matches('+');
                if value.starts_with("++")
                    && (after_run.starts_with(char::is_whitespace) || after_run.contains('+'))
                    || value.contains('\n')
                {
                    continue;
                }
            }
            if matches!(*delimiter, "~" | "^")
                && value.bytes().any(|byte| byte.is_ascii_whitespace())
            {
                continue;
            }
            let next = close + delimiter.len();
            let attributes = style.map(|close| {
                let mut parsed = attrs::Attributes::default();
                parsed.parse(weavon_core::shared::str_range(text, start + 1, close));
                if !parsed.style().is_empty() {
                    parsed
                        .attr
                        .classes
                        .insert(0, weavon_core::shared::text_from(parsed.style()));
                }
                parsed.finish()
            });
            let wrapper = if delimiter.starts_with('#') {
                None
            } else {
                attributes.clone()
            };
            let nodes = weavon_ast::match_name! { *delimiter,
                "+" | "++" => plain_text(value),
                "+++" => html_inlines(self.html(value, depth)?),
                "`" | "``" => {
                    let parsed = self.inline_range(text, index, inner, close, depth + 1, false)?;
                    monospace(parsed)
                },
                ">>" => {
                    let (id, label) = value.split_once(',').unwrap_or((value, ""));
                    vec![self.xref(id, label, depth + 1)?]
                },
                _ => {
                    let contents =
                        self.inline_range(text, index, inner, close, depth + 1, false)?;
                    vec![match *delimiter {
                        "*" | "**" => Inline::Strong(contents),
                        "_" | "__" => Inline::Emph(contents),
                        "~" => Inline::Subscript(contents),
                        "^" => Inline::Superscript(contents),
                        "`\"" => Inline::Quoted(QuoteType::DoubleQuote, contents),
                        "`'" => Inline::Quoted(QuoteType::SingleQuote, contents),
                        _ => Inline::span(
                            attributes.unwrap_or_else(|| {
                                Attr::new("", vec![weavon_core::shared::text_from("mark")], vec![])
                            }),
                            contents,
                        ),
                    }]
                }
            };
            let mut nodes = if let Some(mut wrapper) = wrapper {
                wrapper.attributes.insert_at(
                    0,
                    (
                        weavon_core::shared::text_from("wrapper"),
                        weavon_core::shared::text_from("1"),
                    ),
                );
                vec![Inline::span(wrapper, nodes)]
            } else {
                nodes
            };
            if *delimiter == "+"
                && value.ends_with(char::is_whitespace)
                && !weavon_core::shared::str_range(text, next, end).starts_with(char::is_whitespace)
            {
                nodes.push(Inline::Space);
            }
            return Ok(Some((next, nodes)));
        }
        Ok(None)
    }

    pub(super) fn paragraph(
        &mut self,
        text: &str,
        depth: usize,
        hard: bool,
    ) -> Result<Vec<Inline>> {
        let text = text.trim();
        self.inline_range(text, &Index::new(text), 0, text.len(), depth, hard)
    }

    pub(super) fn resolve(&mut self, document: &mut Pandoc) -> Result<()> {
        let headings = std::mem::take(&mut self.headings);
        let mut stack = Vec::new();
        let mut order = Vec::new();
        for (index, (level, ..)) in headings.iter().enumerate() {
            while stack.last().is_some_and(|(previous, _)| previous >= level) {
                if let Some((_, previous)) = stack.pop() {
                    order.push(previous);
                }
            }
            stack.push((*level, index));
        }
        order.extend(stack.into_iter().rev().map(|(_, index)| index));
        let mut ids = vec![String::new(); headings.len()];
        for i in order {
            let (_, base, generated, separator) = headings.at(i);
            *ids.at_mut(i) = if *generated {
                self.unique_id(base, separator)
            } else {
                base.clone()
            };
        }
        weavon_ast::walk::walk_blocks_mut(document, |block| {
            if let Block::Header(b) = block
                && let Some(index) = b.1.id.strip_prefix('\0').and_then(weavon_data::parse_usize)
                && let Some(id) = ids.get_mut(index)
            {
                let (_, attr, title) = &mut **b;
                if !id.is_empty() {
                    self.define_label(id, title.clone());
                }
                attr.id = std::mem::take(id).into();
            }
        });
        let mut result = Ok(());
        weavon_ast::walk::walk_inlines_mut(document, |inline| {
            if result.is_ok() {
                result = self.resolve_inline(inline, 0);
            }
        });
        result
    }

    fn resolve_inline(&mut self, inline: &mut Inline, depth: usize) -> Result<()> {
        self.depth(depth)?;
        let Inline::RawInline(b) = inline else {
            return Ok(());
        };
        let (format, key) = &mut **b;
        if format.0 == REFERENCE {
            let key = std::mem::take(key);
            let label = if let Some(pos) = self.labels.iter().position(|(k, _)| k == key) {
                let (k, (label, cost)) = self.labels.swap_remove(pos);
                self.charge(cost)?;
                let mut copy = label.clone();
                self.resolve_copy(&mut copy, depth + 1)?;
                self.labels.push((k, (label, cost)));
                copy
            } else {
                vec![Inline::Str(key.clone())]
            };
            *inline = link(&key, label);
        } else if format.0 == NOTE {
            let key = std::mem::take(key);
            let mut contents = if let Some(pos) = self.notes.iter().position(|(k, _)| k == key) {
                let (k, (note, cost)) = self.notes.swap_remove(pos);
                self.charge(cost)?;
                let mut copy = note.clone();
                self.resolve_copy(&mut copy, depth + 1)?;
                self.notes.push((k, (note, cost)));
                copy
            } else {
                self.charge(128)?;
                Vec::new()
            };
            *inline = Inline::Note(vec![Block::Para(std::mem::take(&mut contents))]);
        }
        Ok(())
    }

    fn resolve_copy(&mut self, inlines: &mut Vec<Inline>, depth: usize) -> Result<()> {
        let mut result = Ok(());
        weavon_ast::walk::walk_inlines_mut(inlines, |inline| {
            if result.is_ok() {
                result = self.resolve_inline(inline, depth);
            }
        });
        result
    }

    pub(super) fn define_label(&mut self, id: &str, label: Vec<Inline>) {
        let cost = inline_cost(&label);
        if let Some((_, slot)) = self.labels.iter_mut().find(|(k, _)| k.as_str() == id) {
            *slot = (label, cost);
        } else {
            self.labels
                .push((weavon_core::shared::text_from(id), (label, cost)));
        }
    }

    fn unique_id(&mut self, base: &str, separator: &str) -> String {
        if self.ids.insert(base.into()) {
            return base.into();
        }
        let count = self.suffixes.entry(base.into()).or_insert(2);
        loop {
            let id = format!("{base}{separator}{count}");
            *count += 1;
            if self.ids.insert(id.clone()) {
                return id;
            }
        }
    }
}

fn link(key: &str, label: Vec<Inline>) -> Inline {
    Inline::link(
        Attr::new(
            "",
            vec![weavon_core::shared::text_from("cross-reference")],
            vec![],
        ),
        label,
        Target::new(weavon_data::concat2("#", key), ""),
    )
}

fn typography_at(at: Cursor<'_>, output: &mut Vec<Inline>) -> usize {
    let Cursor {
        i,
        ch,
        tail,
        before,
    } = at;
    if !before.is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '@'))
        && (tail.starts_with("http://")
            || tail.starts_with("https://")
            || tail.starts_with("ftp://"))
    {
        let url = tail
            .split(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '<' | '>' | ']' | '"' | '`'))
            .next()
            .unwrap_or(tail)
            .trim_end_matches([',', '.', ';', ':', ')', '!', '?']);
        output.push(Inline::link(
            Attr::default(),
            vec![Inline::Str(weavon_core::shared::text_from(url))],
            Target::new(url, ""),
        ));
        return i + url.len();
    }
    if ch.is_ascii_alphanumeric()
        && before.is_none_or(|ch| !email_char(ch))
        && let Some(email) = email(tail)
    {
        output.push(Inline::link(
            Attr::default(),
            vec![Inline::Str(weavon_core::shared::text_from(email))],
            Target::new(email, ""),
        ));
        return i + email.len();
    }
    if let Some((token, replacement)) = [
        ("(C)", '©'),
        ("(R)", '®'),
        ("(TM)", '™'),
        ("=>", '⇒'),
        ("->", '→'),
        ("<=", '⇐'),
        ("<-", '←'),
    ]
    .into_iter()
    .find(|(token, _)| tail.starts_with(token))
    {
        push_char(output, replacement);
        return i + token.len();
    }
    let skip = if tail.starts_with("...") {
        push_char(output, '…');
        2
    } else if tail.starts_with("--")
        && !tail.starts_with("---")
        && before.is_some_and(char::is_alphanumeric)
        && weavon_core::shared::str_from(tail, 2).starts_with(char::is_alphanumeric)
    {
        push_char(output, '—');
        push_char(output, '\u{200b}');
        1
    } else if ch == '\'' {
        push_char(output, '’');
        0
    } else {
        push_char(output, ch);
        0
    };
    i + skip + ch.len_utf8()
}

fn push_merged(output: &mut Vec<Inline>, nodes: Vec<Inline>) {
    for node in nodes {
        if let Inline::Str(value) = node {
            if let Some(Inline::Str(text)) = output.last_mut() {
                text.push_str(&value);
            } else {
                output.push(Inline::Str(value));
            }
        } else {
            output.push(node);
        }
    }
}

fn push_char(output: &mut Vec<Inline>, ch: char) {
    if let Some(Inline::Str(text)) = output.last_mut() {
        text.push(ch);
    } else {
        let mut text = Text::default();
        text.push(ch);
        output.push(Inline::Str(text));
    }
}

fn html_inlines(blocks: Vec<Block>) -> Vec<Inline> {
    blocks
        .into_iter()
        .flat_map(|block| match block {
            Block::Plain(inlines) | Block::Para(inlines) => inlines,
            Block::RawBlock(b) => {
                let (format, text) = *b;
                vec![Inline::raw_inline(format, text)]
            }
            _ => Vec::new(),
        })
        .collect()
}

fn entity(text: &str) -> Option<(char, usize)> {
    let end = text.as_bytes().iter().take(35).position(|ch| *ch == b';')?;
    let name = weavon_core::shared::str_range(text, 1, end);
    let value = if let Some(number) = name.strip_prefix('#') {
        let (number, radix) = number
            .strip_prefix(['x', 'X'])
            .map_or((number, 10), |value| (value, 16));
        char::from_u32(u32::from_str_radix(number, radix).ok()?)?
    } else {
        shared::named_entity(name)?.chars().next()?
    };
    Some((value, end + 1))
}

fn email_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '+' | '-')
}

fn email(text: &str) -> Option<&str> {
    let local = text.find(|ch| !email_char(ch))?;
    let domain = weavon_core::shared::str_from(text, local).strip_prefix('@')?;
    let end = domain
        .find(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '.' | '-'))
        .unwrap_or(domain.len());
    let domain = weavon_core::shared::str_to(domain, end).trim_end_matches('.');
    let (host, top) = domain.rsplit_once('.')?;
    (!host.is_empty() && top.len() >= 2)
        .then(|| weavon_core::shared::str_to(text, local + 1 + domain.len()))
}

fn wide(ch: char) -> bool {
    matches!(ch as u32, 0x2e80..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0x20000..=0x3ffff)
}

fn strong_span(class: &str, text: String) -> Inline {
    Inline::span(
        Attr::new("", vec![weavon_core::shared::text_from(class)], vec![]),
        vec![Inline::Strong(vec![Inline::Str(text.into())])],
    )
}

fn angle_link(text: &str) -> Option<(&str, usize)> {
    let value = text.strip_prefix('<')?;
    let end = value.find(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '<' | '>'))?;
    if value.as_bytes().get(end).copied().unwrap_or(0) != b'>' {
        return None;
    }
    let value = weavon_core::shared::str_to(value, end);
    ["http://", "https://", "ftp://"]
        .iter()
        .any(|prefix| value.starts_with(prefix))
        .then_some((value, end + 2))
}

pub(super) fn monospace(mut inlines: Vec<Inline>) -> Vec<Inline> {
    for inline in &mut inlines {
        match inline {
            Inline::Str(text) => *inline = Inline::code(Attr::default(), std::mem::take(text)),
            Inline::Strong(children)
            | Inline::Emph(children)
            | Inline::Superscript(children)
            | Inline::Subscript(children)
            | Inline::Quoted(_, children) => *children = monospace(std::mem::take(children)),
            Inline::Link(b) => {
                let (_, children, _) = &mut **b;
                *children = monospace(std::mem::take(children))
            }
            Inline::Span(b) => {
                let (_, children) = &mut **b;
                *children = monospace(std::mem::take(children))
            }
            _ => {}
        }
    }
    inlines
}

fn inline_cost(inlines: &[Inline]) -> u64 {
    clone_cost(inlines)
}

pub(super) fn block_cost(blocks: &[Block]) -> u64 {
    clone_cost(blocks)
}

struct CloneCost(u64);

impl CloneCost {
    fn add(&mut self, bytes: usize) {
        self.0 = self.0.saturating_add(bytes as u64);
    }

    fn attr(&mut self, attr: &Attr) {
        self.add(attr.id.len());
        for class in &attr.classes {
            self.add(std::mem::size_of::<String>() + class.len());
        }
        for (key, value) in &attr.attributes {
            self.add(std::mem::size_of::<(String, String)>() + key.len() + value.len());
        }
    }

    fn rows(&mut self, rows: &[weavon_ast::Row]) {
        self.add(std::mem::size_of_val(rows));
        for row in rows {
            self.attr(&row.attr);
            self.add(row.cells.len() * std::mem::size_of::<weavon_ast::Cell>());
            for cell in &row.cells {
                self.attr(&cell.attr);
            }
        }
    }
}

impl Visitor for CloneCost {
    fn inline(&mut self, inline: &Inline) {
        use std::mem::size_of;
        self.add(size_of::<Inline>());
        match inline {
            Inline::Str(text) | Inline::Math(_, text) => self.add(text.len()),
            Inline::RawInline(b) => {
                let (format, text) = &**b;
                self.add(format.0.len() + text.len())
            }
            Inline::Code(b) => {
                let (attr, text) = &**b;
                self.attr(attr);
                self.add(text.len());
            }
            Inline::Span(b) => {
                let (attr, _) = &**b;
                self.attr(attr)
            }
            Inline::Link(b) | Inline::Image(b) => {
                let (attr, _, target) = &**b;
                self.attr(attr);
                self.add(target.url.len() + target.title.len());
            }
            _ => {}
        }
    }

    fn block(&mut self, block: &Block) {
        use std::mem::size_of;
        use weavon_ast::{ColSpec, Table, TableBody};
        self.add(size_of::<Block>());
        match block {
            Block::CodeBlock(b) => {
                let (attr, text) = &**b;
                self.attr(attr);
                self.add(text.len());
            }
            Block::RawBlock(b) => {
                let (format, text) = &**b;
                self.add(format.0.len() + text.len())
            }
            Block::Header(b) => {
                let (_, attr, _) = &**b;
                self.attr(attr);
            }
            Block::Figure(b) => {
                let (attr, ..) = &**b;
                self.attr(attr);
            }
            Block::Div(b) => {
                let (attr, _) = &**b;
                self.attr(attr);
            }
            Block::Table(table) => {
                self.add(size_of::<Table>());
                self.attr(&table.attr);
                self.add(table.col_specs.len() * size_of::<ColSpec>());
                self.attr(&table.head.attr);
                self.rows(&table.head.rows);
                self.add(table.bodies.len() * size_of::<TableBody>());
                for body in &table.bodies {
                    self.attr(&body.attr);
                    self.rows(&body.head);
                    self.rows(&body.body);
                }
                self.attr(&table.foot.attr);
                self.rows(&table.foot.rows);
            }
            _ => {}
        }
    }
}

fn clone_cost(nodes: &[impl Walkable]) -> u64 {
    let mut cost = CloneCost(128);
    for node in nodes {
        node.query(&mut cost);
    }
    cost.0
}

#[cfg(test)]
mod tests {
    use super::Index;

    #[test]
    fn dense_delimiters_keep_compact_closing_positions() {
        let input = "+".repeat(100_000);
        let index = Index::new(&input);
        for (kind, advance) in [(0, 4), (1, 3)] {
            assert_eq!(index.closing[kind].get(0), Some(&advance));
            assert_eq!(index.closing[kind].get(75_000), Some(&(75_000 + advance)));
            assert_eq!(index.closing[kind].get(99_999), None);
        }
        assert!(index.closing[2].0.is_empty());
        assert!(
            index
                .closing
                .iter()
                .map(|matches| matches.0.len())
                .sum::<usize>()
                < 2 * input.len()
        );
    }
}
