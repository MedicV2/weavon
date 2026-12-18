use std::path::Path;
use weavon_ast::SortCold as _;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;

use crate::CrateResult as Result;
use weavon_ast::{Attr, Block, Caption, Inline, ListAttributes, MathType};
use weavon_core::{CompatMode, Error, shared};

use super::{State, attrs, include_key};

mod lists;

use lists::{ListScope, callouts, definition, marker, ordered_style};

#[derive(Clone, Copy)]
pub(super) enum Sections<'a> {
    Top,
    Include(&'a str),
    Cell,
    Restricted,
}

impl State<'_> {
    pub(super) fn blocks(
        &mut self,
        lines: &[&str],
        path: &Path,
        depth: usize,
        sections: Sections<'_>,
    ) -> Result<Vec<Block>> {
        self.depth(depth)?;
        let mut output = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            if lines[i].trim().is_empty() || lines[i].starts_with("//") && !is_fence(lines[i], '/')
            {
                i += 1;
                continue;
            }
            if self.attribute_entry(lines, &mut i) {
                continue;
            }
            let attributes = pending(lines, &mut i, self.context.compat_mode());
            if i >= lines.len() {
                break;
            }
            let start = i;
            self.block(
                lines,
                &mut i,
                path,
                (depth, sections),
                attributes,
                &mut output,
            )?;
            if i == start {
                i += 1;
            }
        }
        Ok(output)
    }

    fn block(
        &mut self,
        lines: &[&str],
        i: &mut usize,
        path: &Path,
        scope: (usize, Sections<'_>),
        attributes: attrs::Attributes<'_>,
        output: &mut Vec<Block>,
    ) -> Result<()> {
        let text = lines.get(*i).copied().unwrap_or("").trim_end();
        if let Some((target, "")) = attrs::macro_args(text, "include::") {
            *i += 1;
            let Some((path, content)) = self.include(target, path)? else {
                return Ok(());
            };
            let depth = scope.0 + 1;
            self.depth(depth)?;
            let key = include_key(&path);
            self.includes.push(key);
            let result = self.blocks(
                &content.lines().collect::<Vec<_>>(),
                &path,
                depth,
                Sections::Include(&content),
            );
            self.includes.pop();
            output.push(Block::div(
                Attr::new(
                    "",
                    vec![weavon_core::shared::text_from("included")],
                    vec![(
                        weavon_core::shared::text_from("path"),
                        weavon_core::shared::text_from(path.to_string_lossy().as_ref()),
                    )],
                ),
                result?,
            ));
            return Ok(());
        }
        if let Some(fence) = fence(text) {
            let (_, content) = take_fence(lines, i, text);
            output.extend(self.fenced_block(content, path, scope.0, attributes, fence, text)?);
            return Ok(());
        }
        self.regular_block(lines, i, path, scope, attributes, output)
    }

    fn fenced_block(
        &mut self,
        content: &[&str],
        path: &Path,
        depth: usize,
        attributes: attrs::Attributes<'_>,
        fence: Fence,
        marker: &str,
    ) -> Result<Vec<Block>> {
        let title = attributes.title;
        let quote_attr = (fence == Fence::Quote).then(|| attributes.attr.clone());
        let mut blocks = match fence {
            Fence::Comment => Vec::new(),
            Fence::Literal | Fence::Listing => {
                let content = self.listing_text(content, path, depth)?;
                vec![self.code(&attributes, content, fence == Fence::Listing)]
            }
            Fence::Table => vec![self.table(content, marker, &attributes, path, depth + 1)?],
            Fence::Pass => {
                let mut content = content.join("\n");
                if !content.is_empty() {
                    content.push('\n');
                }
                if weavon_ast::is_name!(attributes.style(), "latexmath" | "asciimath" | "stem") {
                    vec![Block::Para(vec![Inline::Math(
                        MathType::DisplayMath,
                        content.into(),
                    )])]
                } else {
                    self.html(&content, depth)?
                }
            }
            Fence::Quote => {
                let style = attributes.style();
                let mut body = if style == "verse" {
                    vec![Block::Para(self.paragraph(
                        &content.join("\n"),
                        depth + 1,
                        true,
                    )?)]
                } else {
                    self.blocks(content, path, depth + 1, Sections::Restricted)?
                };
                self.attribution(&attributes, &mut body, depth)?;
                vec![Block::BlockQuote(body)]
            }
            Fence::Example | Fence::Sidebar | Fence::Open => {
                let body = self.blocks(content, path, depth + 1, Sections::Restricted)?;
                let default = match fence {
                    Fence::Example => "example",
                    Fence::Sidebar => "sidebar",
                    _ => "",
                };
                let style = attributes.style().to_owned();
                let style = if style.is_empty() { default } else { &style };
                vec![self.styled(attributes, style, body, depth)?]
            }
        };
        if matches!(fence, Fence::Literal | Fence::Listing | Fence::Quote)
            && let Some(title) = title
        {
            blocks = vec![Block::div(
                quote_attr.clone().unwrap_or_default(),
                self.add_title(Some(title), blocks, depth)?,
            )];
        }
        if fence == Fence::Quote && title.is_none() {
            blocks = self.with_title(attributes_for_wrapper(quote_attr), blocks, depth)?;
        }
        Ok(blocks)
    }

    fn regular_block(
        &mut self,
        lines: &[&str],
        i: &mut usize,
        path: &Path,
        (depth, sections): (usize, Sections<'_>),
        mut attributes: attrs::Attributes<'_>,
        output: &mut Vec<Block>,
    ) -> Result<()> {
        let line = lines.copy_at(*i);
        let text = line.trim_end();
        let sections_allowed = !matches!(sections, Sections::Restricted);
        if sections_allowed && let Some((level, heading)) = heading(text) {
            return self.section_heading(
                lines,
                i,
                (depth, sections),
                attributes,
                (level, heading),
                output,
            );
        }
        if text == "toc::[]" {
            output.push(Block::div(Attr::new("toc", vec![], vec![]), vec![]));
            *i += 1;
            return Ok(());
        }
        if let Some((target, value)) =
            attrs::macro_args(text, "video::").or_else(|| attrs::macro_args(text, "audio::"))
        {
            let image = self.image(
                target,
                if value.is_empty() { target } else { value },
                depth + 1,
            )?;
            output.push(Block::Plain(vec![image]));
            *i += 1;
            return Ok(());
        }
        if let Some((target, value)) = attrs::macro_args(text, "image::") {
            let (position, named): (Vec<_>, Vec<_>) =
                attrs::fields(value).partition(|field| !field.contains('='));
            let image = self.image(target, &position.join(","), depth + 1)?;
            let caption = match attributes.title {
                Some(title) => caption(self.inlines(title, depth + 1)?),
                None => Caption::default(),
            };
            let figure = Block::figure(Attr::default(), caption, vec![Block::Plain(vec![image])]);
            for field in named {
                attributes.parse(field);
            }
            if attributes.attr.id.is_empty()
                && let Some(anchor) = attributes.anchor
            {
                let (id, label) = anchor
                    .split_once(',')
                    .map_or((anchor, None), |(id, label)| (id, Some(label)));
                if !id.is_empty()
                    && !id.contains(char::is_whitespace)
                    && (label.is_none() || self.context.compat_mode().is_native())
                {
                    attributes.attr.id = weavon_core::shared::text_from(id);
                    if let Some(label) = label {
                        let label = self.inlines(label.trim(), depth + 1)?;
                        self.define_label(id, label);
                    }
                }
            }
            attributes.attr.attributes.sort_cold();
            attributes.title = None;
            output.extend(self.with_title(attributes, vec![figure], depth)?);
            *i += 1;
            return Ok(());
        }
        if let Some((marker, language)) = code_fence(text)
            && !weavon_ast::is_name!(attributes.style(), "source" | "literal" | "listing")
        {
            let (_, lines) = take_fence(lines, i, marker);
            let mut attr = Attr::default();
            if !language.is_empty() {
                attr.classes.push(weavon_core::shared::text_from(language));
            }
            output.push(Block::code_block(attr, lines.join("\n").into()));
            return Ok(());
        }
        if text == "<<<" {
            attributes
                .attr
                .classes
                .push(weavon_core::shared::text_from("page-break"));
            if !attributes.options.is_empty() {
                attributes.attr.attributes.push((
                    weavon_core::shared::text_from("options"),
                    std::mem::take(&mut attributes.options).join(",").into(),
                ));
            }
            attributes.attr.attributes.push((
                weavon_core::shared::text_from("wrapper"),
                weavon_core::shared::text_from("1"),
            ));
            output.push(Block::div(attributes.finish(), vec![Block::HorizontalRule]));
            *i += 1;
            return Ok(());
        }
        if horizontal(text) {
            output.push(Block::HorizontalRule);
            *i += 1;
            return Ok(());
        }
        if let Some(marker) = marker(text) {
            let block = self.list(
                lines,
                i,
                path,
                &attributes,
                marker,
                depth + 1,
                ListScope::default(),
            )?;
            let style = attributes.style().to_owned();
            attributes.attr.attributes.retain(|(key, _)| key != "start");
            if !style.is_empty() && !ordered_style(&style) && attributes.title.is_some() {
                output.push(self.styled(attributes, &style, vec![block], depth)?);
            } else if attributes.title.is_some() {
                output.push(self.styled(attributes, "", vec![block], depth)?);
            } else {
                if let Some(anchor) = attributes.anchor.take() {
                    attributes.attr.id =
                        weavon_core::shared::text_from(anchor.split(',').next().unwrap_or(anchor));
                }
                output.extend(self.with_title(attributes, vec![block], depth)?);
            }
            return Ok(());
        }
        if let Some((_, count, _)) = definition(text) {
            let mut block = self.definitions(lines, i, path, count, depth + 1)?;
            if attributes.style() == "ordered"
                && let Block::DefinitionList(items) = block
            {
                let items = items
                    .into_iter()
                    .map(|item| vec![Block::DefinitionList(vec![item])])
                    .collect();
                block = Block::ordered_list(ListAttributes::default(), items);
            }
            attributes.attr.attributes.sort_cold();
            output.extend(self.with_title(attributes, vec![block], depth)?);
            return Ok(());
        }
        if text.starts_with([' ', '\t']) && !text.trim().is_empty()
            || weavon_ast::is_name!(attributes.style(), "source" | "literal" | "listing")
        {
            return self.literal_paragraph(lines, i, path, depth, attributes, output);
        }
        self.paragraph_block(lines, i, sections_allowed, depth, attributes, output)
    }

    fn section_heading(
        &mut self,
        lines: &[&str],
        i: &mut usize,
        (depth, sections): (usize, Sections<'_>),
        mut attributes: attrs::Attributes<'_>,
        (level, heading): (usize, &str),
        output: &mut Vec<Block>,
    ) -> Result<()> {
        if level == 0 {
            let (offset, remaining) = if let Sections::Include(content) = sections {
                let start: usize = content.split_inclusive('\n').take(*i).map(str::len).sum();
                (
                    weavon_core::shared::str_to(content, start).chars().count(),
                    weavon_core::shared::str_from(content, start).to_owned(),
                )
            } else {
                let offset = self.header_chars
                    + lines[..*i]
                        .iter()
                        .map(|line| line.chars().count() + 1)
                        .sum::<usize>();
                (
                    offset,
                    weavon_data::concat2(&(lines.get(*i..).unwrap_or_default().join("\n")), "\n\n"),
                )
            };
            return Err(crate::BoxError::from(Error::Parse(
                weavon_core::shared::text_owned(weavon_data::concat_slices(&[
                    "Unexpected ",
                    &shared::show_string(&remaining),
                    " at ",
                    &shared::show_string(self.source_name),
                    " char ",
                    &weavon_data::usize_str(offset),
                ])),
            )));
        }
        let title = self.inlines(heading, depth)?;
        let discrete = attributes.style() == "discrete";
        let level = if discrete {
            level
        } else {
            while self
                .sections
                .last()
                .is_some_and(|previous| *previous >= level)
            {
                self.sections.pop();
            }
            self.sections.push(level);
            self.sections.len()
        };
        if let Some(anchor) = attributes.anchor {
            attributes.attr.id =
                weavon_core::shared::text_from(anchor.split(',').next().unwrap_or(anchor));
        }
        let prefix = self.attributes.get("idprefix").map_or("_", String::as_str);
        let separator = self
            .attributes
            .get("idseparator")
            .map_or("_", String::as_str);
        let generated = attributes.attr.id.is_empty() && !discrete;
        let base = if generated {
            let title = shared::stringify(&title).to_lowercase();
            weavon_data::concat2(
                prefix,
                &(title
                    .split(|ch: char| ch.is_whitespace() || matches!(ch, '.' | '-'))
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(separator)),
            )
        } else {
            attributes.attr.id.to_string()
        };
        // Record this heading without changing headings from HTML passthrough.
        attributes.attr.id = weavon_core::shared::text_owned(weavon_data::prefix_u64(
            "\0",
            (self.headings.len()) as u64,
        ));
        self.headings
            .push((level, base, generated, separator.into()));
        output.push(Block::header(level as i64, attributes.finish(), title));
        *i += 1;
        Ok(())
    }

    fn literal_paragraph(
        &mut self,
        lines: &[&str],
        i: &mut usize,
        path: &Path,
        depth: usize,
        attributes: attrs::Attributes<'_>,
        output: &mut Vec<Block>,
    ) -> Result<()> {
        let indented = lines[*i].trim_end().starts_with([' ', '\t']);
        let start = *i;
        *i += 1;
        while let Some(next) = lines.get(*i).filter(|next| !next.trim().is_empty()) {
            if indented && !next.starts_with([' ', '\t']) {
                break;
            }
            *i += 1;
        }
        let slice = lines.get(start..*i).unwrap_or_default();
        let content = if indented {
            let indent = slice
                .iter()
                .map(|line| line.len() - line.trim_start_matches([' ', '\t']).len())
                .min()
                .unwrap_or(0);
            slice
                .iter()
                .map(|line| weavon_core::shared::str_from(line, indent))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            self.listing_text(slice, path, depth)?
        };
        let block = self.code(
            &attributes,
            content,
            matches!(attributes.style(), "source" | "listing"),
        );
        output.extend(self.with_title(
            attrs::Attributes {
                title: attributes.title,
                ..attrs::Attributes::default()
            },
            vec![block],
            depth,
        )?);
        Ok(())
    }

    fn paragraph_block(
        &mut self,
        lines: &[&str],
        i: &mut usize,
        sections_allowed: bool,
        depth: usize,
        attributes: attrs::Attributes<'_>,
        output: &mut Vec<Block>,
    ) -> Result<()> {
        let line = lines[*i];
        let start = *i;
        *i += 1;
        let conditional = ["ifdef::", "ifndef::", "ifeval::"]
            .iter()
            .any(|prefix| line.starts_with(prefix));
        let mode = self.context.compat_mode();
        while lines
            .get(*i)
            .is_some_and(|line| !interrupt(line, sections_allowed && !conditional, mode))
        {
            *i += 1;
        }
        let value = lines
            .get(start..*i)
            .unwrap_or_default()
            .iter()
            .filter(|line| !is_comment(line))
            .copied()
            .collect::<Vec<_>>()
            .join("\n");
        let (style, value) = value
            .split_once(": ")
            .filter(|(style, _)| admonition(style).is_some())
            .unwrap_or(("", &value));
        let mut inline = self.paragraph(
            value,
            depth,
            attributes.option("hardbreaks")
                || self.attributes.contains_key("hardbreaks")
                || attributes.style() == "verse",
        )?;
        if let Some(anchor) = attributes.anchor {
            let (id, label) = anchor.split_once(',').unwrap_or((anchor, anchor));
            let label = self.inlines(label, depth + 1)?;
            self.define_label(id, label);
            inline.insert(0, Inline::span(Attr::new(id, vec![], vec![]), vec![]));
        }
        let block = Block::Para(inline);
        let style = if style.is_empty() {
            attributes.style().to_owned()
        } else {
            style.into()
        };
        if matches!(style.as_str(), "quote" | "verse") {
            let mut body = vec![block];
            self.attribution(&attributes, &mut body, depth)?;
            output.extend(self.with_title(attributes, vec![Block::BlockQuote(body)], depth)?);
        } else if admonition(&style).is_some() {
            output.push(self.styled(attributes, &style, vec![block], depth)?);
        } else if matches!(style.as_str(), "example" | "sidebar") {
            if attributes.title.is_some()
                || !attributes.attr.is_empty()
                || !attributes.options.is_empty()
            {
                output.push(self.styled(attributes, "", vec![block], depth)?);
            } else {
                output.push(block);
            }
        } else if attributes.title.is_some() && attributes.option("collapsible") {
            output.push(self.styled(attributes, "", vec![block], depth)?);
        } else {
            output.extend(self.with_title(attributes, vec![block], depth)?);
        }
        Ok(())
    }

    fn attribution(
        &mut self,
        attrs: &attrs::Attributes<'_>,
        body: &mut Vec<Block>,
        depth: usize,
    ) -> Result<()> {
        let attribution = attrs
            .position
            .iter()
            .skip(1)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        if !attribution.is_empty() {
            body.push(Block::Para(
                self.inlines(&weavon_data::concat2("— ", &attribution), depth + 1)?,
            ));
        }
        Ok(())
    }

    fn with_title(
        &mut self,
        attributes: attrs::Attributes<'_>,
        blocks: Vec<Block>,
        depth: usize,
    ) -> Result<Vec<Block>> {
        let title = attributes.title;
        let mut attr = attributes.finish();
        if attr.is_empty() && title.is_none() {
            return Ok(blocks);
        }
        attr.attributes.insert_at(
            0,
            (
                weavon_core::shared::text_from("wrapper"),
                weavon_core::shared::text_from("1"),
            ),
        );
        Ok(vec![Block::div(
            attr,
            self.add_title(title, blocks, depth)?,
        )])
    }

    fn add_title(
        &mut self,
        title: Option<&str>,
        mut blocks: Vec<Block>,
        depth: usize,
    ) -> Result<Vec<Block>> {
        if let Some(title) = title {
            blocks.insert_at(
                0,
                Block::div(
                    Attr::new("", vec![weavon_core::shared::text_from("title")], vec![]),
                    vec![Block::Para(self.inlines(title, depth + 1)?)],
                ),
            );
        }
        Ok(blocks)
    }

    fn styled(
        &mut self,
        attributes: attrs::Attributes<'_>,
        style: &str,
        blocks: Vec<Block>,
        depth: usize,
    ) -> Result<Block> {
        let title = attributes.title.or_else(|| admonition(style));
        let mut attr = attributes.finish();
        if !style.is_empty() {
            attr.classes.insert(0, style.to_ascii_lowercase().into());
        }
        Ok(Block::div(attr, self.add_title(title, blocks, depth)?))
    }

    fn listing_text(&mut self, lines: &[&str], parent: &Path, depth: usize) -> Result<String> {
        self.depth(depth)?;
        let mut output = String::new();
        let mut first = true;
        for line in lines {
            let included;
            let text = if let Some((target, _)) = attrs::macro_args(line.trim(), "include::") {
                let Some((path, value)) = self.include(target, parent)? else {
                    continue;
                };
                self.depth(depth + 1)?;
                let key = include_key(&path);
                self.includes.push(key);
                let result =
                    self.listing_text(&value.lines().collect::<Vec<_>>(), &path, depth + 1);
                self.includes.pop();
                included = result?;
                &included
            } else {
                *line
            };
            if !first {
                output.push('\n');
            }
            first = false;
            output.push_str(text);
        }
        Ok(output)
    }

    fn code(
        &self,
        attributes: &attrs::Attributes<'_>,
        mut content: String,
        listing: bool,
    ) -> Block {
        let mut attr = attributes.attr.clone();
        if let Some(style) = attributes.position.first().filter(|value| {
            !value.is_empty()
                && !weavon_ast::is_name!(value.as_str(), "source" | "listing" | "literal")
        }) {
            attr.classes
                .insert(0, weavon_core::shared::text_from(style.as_str()));
        }
        if listing {
            if attributes.option("linenums") && attributes.style() != "source" {
                attr.classes.retain(|class| {
                    !attributes
                        .position
                        .iter()
                        .any(|pos| pos.as_str() == class.as_str())
                });
            } else if let Some(language) = attributes
                .position
                .get(1)
                .filter(|language| !language.is_empty())
            {
                attr.classes
                    .insert(0, weavon_core::shared::text_from(language.as_str()));
            }
            if !attributes.options.is_empty() {
                attr.attributes.push((
                    weavon_core::shared::text_from("options"),
                    attributes.options.join(",").into(),
                ));
            }
            attr.attributes.retain(|(key, _)| key != "start");
            content = callouts(&content);
        } else {
            content.push('\n');
        }
        Block::code_block(attr, content.into())
    }
}

pub(super) fn caption(inlines: Vec<Inline>) -> Caption {
    Caption {
        short: None,
        long: vec![Block::Plain(inlines)],
    }
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let first = line.as_bytes().first()?;
    if !matches!(first, b'=' | b'#') {
        return None;
    }
    let count = line.bytes().take_while(|byte| byte == first).count();
    let title = weavon_core::shared::str_from(line, count)
        .strip_prefix(' ')?
        .trim();
    (!title.is_empty()).then_some((count - 1, title))
}

/// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> reads an anchor line
/// that ends in a space as text.
fn pending<'a>(lines: &[&'a str], i: &mut usize, mode: CompatMode) -> attrs::Attributes<'a> {
    let mut attributes = attrs::Attributes::default();
    while let Some(&line) = lines.get(*i) {
        let text = line.trim_end();
        if let Some(value) = text
            .strip_prefix("[[")
            .and_then(|value| value.strip_suffix("]]"))
            .filter(|_| mode.is_native() || text.len() == line.len())
        {
            attributes.anchor = Some(value);
        } else if let Some(value) = attribute_line(text) {
            attributes.parse(value);
        } else if let Some(title) = title_line(text) {
            attributes.title = Some(title);
        } else {
            break;
        }
        *i += 1;
    }
    attributes
}

fn attribute_line(text: &str) -> Option<&str> {
    let value = text.strip_prefix('[')?.strip_suffix(']')?;
    (!value.starts_with('[') && !value.contains(']')).then_some(value)
}

fn title_line(text: &str) -> Option<&str> {
    let value = text.strip_prefix('.')?;
    value
        .starts_with(|ch: char| !ch.is_whitespace() && ch != '.')
        .then_some(value)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fence {
    Comment,
    Literal,
    Listing,
    Pass,
    Quote,
    Example,
    Sidebar,
    Open,
    Table,
}

fn is_fence(line: &str, delimiter: char) -> bool {
    line.len() >= 4 && line.bytes().all(|ch| ch == delimiter as u8)
}

fn fence(line: &str) -> Option<Fence> {
    let first = line.chars().next()?;
    if line == "--" {
        return Some(Fence::Open);
    }
    if matches!(first, '|' | ':' | ',' | '!')
        && weavon_core::shared::str_from(line, 1).starts_with("===")
        && weavon_core::shared::str_from(line, 1)
            .bytes()
            .all(|ch| ch == b'=')
    {
        return Some(Fence::Table);
    }
    if !first.is_ascii() || !is_fence(line, first) {
        return None;
    }
    Some(match first {
        '/' => Fence::Comment,
        '.' => Fence::Literal,
        '-' => Fence::Listing,
        '+' => Fence::Pass,
        '_' => Fence::Quote,
        '=' => Fence::Example,
        '*' => Fence::Sidebar,
        _ => return None,
    })
}

fn take_fence<'a, 'b>(lines: &'a [&'b str], i: &mut usize, fence: &str) -> (usize, &'a [&'b str]) {
    let position = *i;
    let start = position + 1;
    let end = lines
        .get(start..)
        .unwrap_or_default()
        .iter()
        .position(|line| line.trim_end() == fence)
        .map_or(lines.len(), |end| end + start);
    *i = (end + 1).min(lines.len());
    (position, lines.get(start..end).unwrap_or_default())
}

fn horizontal(line: &str) -> bool {
    (line.len() >= 3 && line.bytes().all(|ch| ch == b'\''))
        || weavon_ast::is_name!(line, "---" | "***" | "- - -" | "* * *" | "_ _ _")
}

/// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> continues the text
/// over heading, anchor, title and block macro lines.
fn interrupt(line: &str, sections: bool, mode: CompatMode) -> bool {
    let text = line.trim_end();
    text.trim().is_empty()
        || fence(text).is_some()
        || horizontal(text)
        || code_fence(text).is_some()
        || text == "<<<"
        || attribute_line(text).is_some()
        || marker(text).is_some()
        || definition(text).is_some()
        || attrs::macro_args(text, "include::").is_some_and(|(_, value)| value.is_empty())
        || mode.is_native()
            && (sections && heading(text).is_some()
                || text.starts_with("[[") && text.ends_with("]]")
                || title_line(text).is_some()
                || ["image::", "video::", "audio::", "toc::"]
                    .into_iter()
                    .any(|name| attrs::macro_args(text, name).is_some()))
}

fn admonition(style: &str) -> Option<&'static str> {
    Some(weavon_ast::match_name! { style,
        "NOTE" => "Note",
        "TIP" => "Tip",
        "IMPORTANT" => "Important",
        "WARNING" => "Warning",
        "CAUTION" => "Caution",
        _ => return None,
    })
}

fn attributes_for_wrapper(attr: Option<Attr>) -> attrs::Attributes<'static> {
    attrs::Attributes {
        attr: attr.unwrap_or_default(),
        ..attrs::Attributes::default()
    }
}

fn code_fence(line: &str) -> Option<(&str, &str)> {
    let count = line.bytes().take_while(|ch| *ch == b'`').count();
    (count >= 3).then(|| {
        (
            weavon_core::shared::str_to(line, count),
            weavon_core::shared::str_from(line, count).trim(),
        )
    })
}

fn is_comment(line: &str) -> bool {
    line == "//" || line.starts_with("// ")
}
