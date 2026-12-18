use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText as _;

use crate::CrateResult as Result;
use weavon_ast::{Attr, Block, Format, Inline, MetaValue, Text};
use weavon_core::{Extension, LogMessage, SourcePos};

use super::blocks::{
    Boundaries, block_mark, comment, comment_with_text, fixed, heading, heading_tags,
    note_definition,
};
use super::lists::{is_list_block, marker};
use super::{Footnote, Parser};

pub(super) fn directive(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.trim_start().strip_prefix("#+")?.split_once(':')?;
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .then(|| (name, value.trim()))
}

pub(super) fn document_directive(key: &str) -> bool {
    weavon_data::cold::contains_line(weavon_data::cold::ORG_DIRECTIVES, &key.to_ascii_lowercase())
}

pub(super) struct Words<'a>(&'a str);

impl<'a> Iterator for Words<'a> {
    type Item = &'a str;

    #[inline(never)]
    fn next(&mut self) -> Option<&'a str> {
        self.0 = self.0.trim_start();
        let first = self.0.chars().next()?;
        let end = match first {
            '"' => weavon_core::shared::str_from(self.0, 1)
                .find('"')
                .map(|i| i + 2),
            '(' => self.0.find(')').map(|i| i + 1),
            _ => self.0.find(char::is_whitespace),
        }
        .unwrap_or(self.0.len());
        let (word, rest) = self.0.split_at(end);
        self.0 = rest;
        Some(word)
    }
}

pub(super) fn words(input: &str) -> Words<'_> {
    Words(input)
}

pub(super) fn attributes(input: &str) -> Vec<(Text, Text)> {
    let mut pairs = Vec::new();
    let mut current = None::<(Text, Text)>;
    for word in words(input) {
        if let Some(key) = word.strip_prefix(':').filter(|key| !key.is_empty()) {
            if let Some((key, value)) = current.take() {
                pairs.push((
                    key,
                    if value.is_empty() {
                        weavon_core::shared::text_from("yes")
                    } else {
                        value
                    },
                ));
            }
            current = Some((weavon_core::shared::text_from(key), Text::default()));
        } else if let Some((_, value)) = &mut current {
            if !value.is_empty() {
                value.push(' ');
            }
            value.push_str(word.trim_matches('"'));
        }
    }
    if let Some((key, value)) = current {
        pairs.push((
            key,
            if value.is_empty() {
                weavon_core::shared::text_from("yes")
            } else {
                value
            },
        ));
    }
    pairs
}

/// Reads the parameters of a block start line: Org `:key value` pairs, or
/// Python `key=value` pairs, or else one `parameters` attribute with the text.
pub(super) fn block_parameters(args: &str) -> Vec<(Text, Text)> {
    let args = args.trim();
    if args.is_empty() {
        return Vec::new();
    }
    org_parameters(args)
        .or_else(|| python_parameters(args))
        .unwrap_or_else(|| {
            vec![(
                weavon_core::shared::text_from("parameters"),
                weavon_core::shared::text_from(args),
            )]
        })
}

fn parameter_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "-_".contains(c))
}

/// Splits text at white space. A word that starts with a quote goes to the
/// next quote and comes back without the quotes, marked `true`.
fn parameter_words(mut input: &str) -> Option<Vec<(&str, bool)>> {
    let mut words = Vec::new();
    loop {
        input = input.trim_start();
        if input.is_empty() {
            return Some(words);
        }
        if let Some(rest) = input.strip_prefix('"') {
            let close = rest.find('"')?;
            if weavon_core::shared::str_from(rest, close + 1)
                .starts_with(|c: char| !c.is_whitespace())
            {
                return None;
            }
            words.push((weavon_core::shared::str_to(rest, close), true));
            input = weavon_core::shared::str_from(rest, close + 1);
        } else {
            let end = input.find(char::is_whitespace).unwrap_or(input.len());
            words.push((weavon_core::shared::str_to(input, end), false));
            input = weavon_core::shared::str_from(input, end);
        }
    }
}

fn org_parameters(args: &str) -> Option<Vec<(Text, Text)>> {
    let words = parameter_words(args)?;
    let mut pairs = Vec::new();
    let mut index = 0;
    while let Some(&(word, quoted)) = words.get(index) {
        let key = word
            .strip_prefix(':')
            .filter(|key| !quoted && parameter_name(key))?;
        index += 1;
        let value: Text = match words.get(index) {
            Some(&(value, true)) => {
                index += 1;
                weavon_core::shared::text_from(value)
            }
            Some(_) => {
                let mut parts = Vec::new();
                while let Some(&(part, quoted)) = words.get(index) {
                    if part.starts_with(':') && !quoted {
                        break;
                    }
                    if quoted || part.starts_with('"') {
                        return None;
                    }
                    parts.push(part);
                    index += 1;
                }
                weavon_core::shared::text_owned(parts.join(" "))
            }
            None => return None,
        };
        pairs.push((weavon_core::shared::text_from(key), value));
    }
    Some(pairs)
}

fn python_parameters(args: &str) -> Option<Vec<(Text, Text)>> {
    let mut out = Vec::new();
    for word in args.split_whitespace() {
        let (key, value) = word.split_once('=')?;
        if !parameter_name(key) || !parameter_name(value) {
            return None;
        }
        out.push((
            weavon_core::shared::text_from(key),
            weavon_core::shared::text_from(value),
        ));
    }
    Some(out)
}

#[derive(Default)]
pub(super) struct Affiliated<'a> {
    pub id: &'a str,
    pub caption: String,
    pub html: Vec<(Text, Text)>,
}

impl<'a> Affiliated<'a> {
    pub(super) fn read(&mut self, line: &'a str) -> bool {
        let Some((key, value)) = directive(line) else {
            return false;
        };
        weavon_ast::match_name! { key.to_ascii_lowercase().as_str(),
            "name" | "label" => self.id = value,
            "results" | "attr_latex" => {},
            "caption" => {
                if !self.caption.is_empty() {
                    self.caption.push(' ');
                }
                self.caption.push_str(value);
            },
            "attr_html" => self.html.extend(attributes(value)),
            _ => return false,
        }
        true
    }

    pub(super) fn attr(&self) -> Attr {
        Attr::new(self.id, vec![], self.html.clone())
    }
}

impl Parser<'_> {
    pub(super) fn collect(&mut self, lines: &[&str], depth: usize) {
        if self.check_depth(depth).is_err() {
            return;
        }
        let boundaries = Boundaries::new(lines);
        let mut index = 0;
        while let Some(&line) = lines.get(index) {
            if let Some(end) = boundaries.block_end(index)
                && let Some((kind, _)) = block_mark(line, "#+begin_")
            {
                weavon_ast::match_name! { kind.to_ascii_lowercase().as_str(),
                    "src" | "example" | "comment" | "export" | "html" | "latex" | "ascii" => {},
                    "verse" => {
                        for line in lines.get(index + 1..end).unwrap_or_default() {
                            self.collect_inline_definitions(line, depth + 1);
                        }
                    },
                    _ => self.collect(lines.get(index + 1..end).unwrap_or_default(), depth + 1),
                }
                index = end + 1;
                continue;
            }
            if note_definition(line).is_none()
                && let Some(end) = boundaries.opaque_end(index)
            {
                index = end + 1;
                continue;
            }
            if let Some((name, value)) = directive(line) {
                self.global_keyword(&name.to_ascii_lowercase(), value);
            } else if let Some((label, first)) = note_definition(line) {
                let end = boundaries.note_end(lines, index, self.enabled(Extension::FancyLists));
                let blank =
                    |index: usize| lines.get(index).is_none_or(|line| line.trim().is_empty());
                let blank_or_end_after = blank(end) || blank(end - 1);
                let mut body = first.to_owned();
                index += 1;
                while index < end {
                    body.push('\n');
                    if let Some(last) = boundaries.opaque_end(index) {
                        for (offset, line) in lines.at(index..=last).iter().enumerate() {
                            if offset > 0 {
                                body.push('\n');
                            }
                            body.push_str(line);
                        }
                        index = last + 1;
                        continue;
                    }
                    let line = lines.get(index).copied().unwrap_or("");
                    if let Some((name, value)) =
                        directive(line).filter(|(key, _)| document_directive(key))
                    {
                        self.global_keyword(&name.to_ascii_lowercase(), value);
                        // A comment keeps the place of the keyword, which is
                        // not a blank line.
                        body.extend(line.chars().take_while(|&c| c == ' ' || c == '\t'));
                        body.push('#');
                    } else {
                        body.push_str(line);
                    }
                    index += 1;
                }
                if let Some((_, slot)) = self.notes.iter_mut().find(|(k, _)| k == label) {
                    *slot = Footnote::Blocks {
                        body,
                        blank_or_end_after,
                    };
                } else {
                    let note = Footnote::Blocks {
                        body,
                        blank_or_end_after,
                    };
                    self.notes.push((label.into(), note));
                }
                continue;
            } else if let Some((_, title)) = heading(line) {
                self.collect_inline_definitions(heading_tags(title).0, depth + 1);
            } else if !line.trim().is_empty()
                && !comment(line)
                && fixed(line).is_none()
                && !line.trim_start().starts_with("#+")
            {
                let end = self.paragraph_end(lines, &boundaries, index);
                self.collect_inline_definitions(
                    &lines.get(index..end).unwrap_or_default().join("\n"),
                    depth + 1,
                );
                index = end;
                continue;
            }
            index += 1;
        }
    }

    pub(super) fn has_select_tags(&self, lines: &[&str]) -> bool {
        Boundaries::new(lines).headings(lines).any(|(_, _, title)| {
            heading_tags(title)
                .1
                .iter()
                .any(|tag| self.select.iter().any(|selected| selected == tag))
        })
    }

    fn global_keyword(&mut self, name: &str, value: &str) {
        weavon_ast::match_name! { name,
            "options" => self.export_options(value, true),
            "select_tags" | "export_select_tags" => {
                self.select = value.split_whitespace().map(str::to_owned).collect();
            },
            "exclude_tags" => {
                if !self.custom_exclude {
                    self.exclude.clear();
                    self.custom_exclude = true;
                }
                self.exclude
                    .extend(value.split_whitespace().map(str::to_owned));
            },
            "title" => self.titles.push(value.to_owned()),
            "link" => {
                if let Some((key, body)) = value.split_once(char::is_whitespace) {
                    self.abbreviations
                        .insert(key.into(), body.trim_start().into());
                }
            },
            _ => {}
        }
    }

    fn export_options(&mut self, input: &str, global: bool) {
        let mut words = words(input).peekable();
        while let Some(option) = words.next() {
            let Some((key, mut value)) = option.split_once(':') else {
                if global {
                    self.context.report(LogMessage::UnknownOrgExportOption(
                        weavon_core::shared::text_from(option),
                    ));
                }
                continue;
            };
            let mut list = String::new();
            if value.starts_with('(') && !value.ends_with(')') {
                list.push_str(value);
                for word in words.by_ref() {
                    list.push(' ');
                    list.push_str(word);
                    if word.ends_with(')') {
                        break;
                    }
                }
                value = &list;
            }
            if value.is_empty() && words.peek().is_some_and(|word| !word.contains(':')) {
                value = words.next().unwrap_or_default();
            }
            if weavon_ast::is_name!(
                key,
                "tags" | "todo" | "arch" | "d" | "p" | "H" | "author" | "email"
            ) {
                if global {
                    self.settings.insert(key.into(), value.into());
                }
            } else if weavon_ast::is_name!(key, "^" | "*" | "'" | "-" | "e" | "f" | "tex" | "\\n") {
                if !global {
                    self.settings.insert(key.into(), value.into());
                }
            } else if global
                && !weavon_ast::is_name!(
                    key,
                    "toc"
                        | "pri"
                        | "c"
                        | "stat"
                        | "title"
                        | "num"
                        | "creator"
                        | "date"
                        | "inline"
                        | "timestamp"
                        | "prop"
                        | "<"
                )
            {
                self.context.report(LogMessage::UnknownOrgExportOption(
                    weavon_core::shared::text_owned(weavon_data::concat3(key, ":", value)),
                ));
            }
        }
    }

    fn todo_keywords(&mut self, value: &str) {
        if !self.custom_keywords {
            self.keywords.clear();
            self.custom_keywords = true;
        }
        let mut done = false;
        let mut words = value.split_whitespace().peekable();
        let explicit = value.split_whitespace().any(|word| word == "|");
        while let Some(word) = words.next() {
            if word == "|" {
                done = true;
            } else {
                let word = word.split('(').next().unwrap_or(word);
                let val = done || (!explicit && words.peek().is_none());
                if let Some((_, slot)) = self.keywords.iter_mut().find(|(k, _)| k == word) {
                    *slot = val;
                } else {
                    self.keywords.push((word.into(), val));
                }
            }
        }
    }

    pub(super) fn keyword(
        &mut self,
        line: &str,
        key: &str,
        value: &str,
        depth: usize,
        number: usize,
    ) -> Result<Vec<Block>> {
        let name = key.to_ascii_lowercase();
        weavon_ast::match_name! { name.as_str(),
            "options" => self.export_options(value, false),
            "todo" | "seq_todo" | "typ_todo" => self.todo_keywords(value),
            "macro" => {
                if let Some((key, body)) = value.split_once(char::is_whitespace) {
                    self.macros.insert(key.into(), body.trim_start().into());
                }
            },
            "select_tags" | "export_select_tags" | "exclude_tags" | "link" => {},
            "title" | "subtitle" | "date" | "institute" | "keywords" | "description" | "nocite"
            | "author" => {
                if name != "author" || self.setting("author", "t") != "nil" {
                    let content = self.inlines(value, depth + 1)?;
                    if matches!(name.as_str(), "title" | "author")
                        && let Some(MetaValue::MetaInlines(previous)) =
                            self.meta.0.get_mut(name.as_str())
                    {
                        previous.push(Inline::SoftBreak);
                        previous.extend(content);
                    } else {
                        self.meta.insert(name, MetaValue::MetaInlines(content));
                    }
                }
            },
            "email" | "language" | "creator" => {
                if name != "email" || self.setting("email", "t") != "nil" {
                    let key = if name == "language" { "lang" } else { &name };
                    self.meta.insert(
                        key,
                        MetaValue::MetaString(weavon_core::shared::text_from(value)),
                    );
                }
            },
            "bibliography" => {
                for path in words(value) {
                    self.append_meta(
                        "bibliography",
                        MetaValue::MetaString(path.trim_matches('"').into_text()),
                    );
                }
            },
            "html_head" | "html_head_extra" | "latex_header" | "latex_header_extra" => {
                let format = if name.starts_with("html") {
                    "html"
                } else {
                    "latex"
                };
                self.append_meta(
                    "header-includes",
                    MetaValue::MetaInlines(vec![Inline::raw_inline(
                        Format::new(format),
                        weavon_core::shared::text_from(value),
                    )]),
                );
            },
            "html" | "latex" | "texinfo" | "beamer" => {
                return Ok(vec![Block::raw_block(
                    Format::new(name),
                    weavon_core::shared::text_from(value),
                )]);
            },
            "include" => return self.include(line, value, depth, number),
            _ => {
                return Ok(vec![Block::raw_block(
                    Format::new("org"),
                    weavon_core::shared::text_from(line.trim_start()),
                )]);
            }
        }
        Ok(Vec::new())
    }

    fn append_meta(&mut self, key: &str, value: MetaValue) {
        let item = self
            .meta
            .0
            .entry(weavon_core::shared::text_from(key))
            .or_insert_with(|| MetaValue::MetaList(Vec::new()));
        if let MetaValue::MetaList(values) = item {
            values.push(value);
        }
    }

    fn include(
        &mut self,
        line: &str,
        value: &str,
        depth: usize,
        number: usize,
    ) -> Result<Vec<Block>> {
        let raw = || {
            vec![Block::raw_block(
                Format::new("org"),
                weavon_core::shared::text_from(line.trim_start()),
            )]
        };
        let mut args = words(value).peekable();
        let Some(file) = args
            .next()
            .filter(|name| name.starts_with('"') && name.ends_with('"'))
        else {
            return Ok(raw());
        };
        let file = file.trim_matches('"');
        let kind = args
            .next_if(|word| !word.starts_with(':'))
            .unwrap_or_default();
        let lang = args
            .next_if(|word| !word.starts_with(':'))
            .unwrap_or_default();
        if (kind == "src" && !lang.bytes().all(|byte| byte.is_ascii_alphanumeric()))
            || (kind == "export" && lang.is_empty())
        {
            return Ok(raw());
        }
        let settings = attributes(&args.collect::<Vec<_>>().join(" "));
        let field = |name| {
            settings
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, val)| val.as_str())
        };
        if self.active_includes.len() >= self.context.limits.max_nesting_depth.min(32) {
            return Ok(Vec::new());
        }
        self.check_depth(depth + 1)?;
        if self.includes_exhausted {
            return Ok(Vec::new());
        }
        let limit = usize::try_from(self.remaining()).unwrap_or(usize::MAX);
        let mut visited = HashSet::new();
        let current = normalized(Path::new(&self.source));
        for path in self.include_paths(Path::new(file)) {
            let path = path
                .components()
                .filter(|part| *part != Component::CurDir)
                .collect::<std::path::PathBuf>();
            let key = normalized(&path);
            if self.active_includes.contains(&key) || current == key {
                return Ok(Vec::new());
            }
            if !visited.insert(key.clone()) {
                continue;
            }
            let keep_backslash = file.contains('\\')
                || self.source.contains('\\')
                || self
                    .context
                    .state
                    .resource_path
                    .iter()
                    .any(|p| p.contains('\\'));
            let host_path = if keep_backslash {
                path.to_string_lossy().into_owned()
            } else {
                path.to_string_lossy().replace('\\', "/")
            };
            let bytes = match self.context.host().read_file_limited(&host_path, limit) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == ErrorKind::FileTooLarge => {
                    self.includes_exhausted = true;
                    return Ok(Vec::new());
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::NotFound
                            | ErrorKind::PermissionDenied
                            | ErrorKind::Unsupported
                            | ErrorKind::InvalidData
                    ) =>
                {
                    continue;
                }
                Err(error) => {
                    return Err(crate::BoxError::from(crate::app_err_fmt(format_args!(
                        "{}: {error}",
                        path.display()
                    ))));
                }
            };
            self.charge(bytes.len() as u64)?;
            let Ok(source) = std::str::from_utf8(&bytes) else {
                break;
            };
            let slice = field("lines")
                .and_then(|value| value.split_once('-'))
                .map_or(source, |(start, end)| select_lines(source, start, end));
            if weavon_ast::is_name!(kind, "src" | "example" | "export") {
                return Ok(literal(kind, lang, slice.to_owned()));
            }
            let lines = slice.lines().collect::<Vec<_>>();
            if !slice.ends_with('\n')
                && let Some((&last, head)) = lines.split_last()
                && ((needs_newline(last)
                    && !Boundaries::new(&lines).closes_opaque_block(head.len()))
                    // The read of a file of comment lines fails in the same way.
                    || (comment_with_text(last) && lines.iter().all(|line| comment(line))))
            {
                return Ok(raw());
            }
            let shift = field("minlevel")
                .and_then(weavon_data::parse_i64)
                .map_or(0, |level| {
                    let minimum = Boundaries::new(&lines)
                        .headings(&lines)
                        .map(|(_, level, _)| level)
                        .min()
                        .unwrap_or(1);
                    level.saturating_sub(minimum)
                });
            let old_shift = std::mem::replace(&mut self.heading_shift, shift);
            let old_source =
                std::mem::replace(&mut self.source, path.to_string_lossy().into_owned());
            self.active_includes.push(current);
            let unterminated_end_address = std::mem::replace(
                &mut self.unterminated_end_address,
                (!slice.ends_with('\n')).then(|| slice.as_ptr() as usize + slice.len()),
            );
            self.collect(&lines, depth + 1);
            let select = self.has_select_tags(&lines);
            // The included lines run on into the lines after the keyword.
            let blank_or_end_after = std::mem::replace(&mut self.blank_or_end_after, false);
            let result = self.included_blocks(&lines, !slice.ends_with('\n'), depth + 1, select);
            self.blank_or_end_after = blank_or_end_after;
            self.unterminated_end_address = unterminated_end_address;
            self.active_includes.pop();
            self.source = old_source;
            self.heading_shift = old_shift;
            return result;
        }
        self.context.report(LogMessage::CouldNotLoadIncludeFile(
            weavon_core::shared::text_from(file),
            SourcePos::new(
                &self.source,
                u32::try_from(number).unwrap_or(u32::MAX).saturating_add(1),
                1,
            ),
        ));
        Ok(literal(kind, lang, String::new()))
    }

    fn include_paths(&mut self, resource: &Path) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        if !self.context.host().is_sandboxed() {
            if !resource.is_absolute() {
                if let Some(parent) = Path::new(&self.source)
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                {
                    paths.push(parent.join(resource));
                }
                paths.extend(
                    self.context
                        .state
                        .resource_path
                        .iter()
                        .map(|path| Path::new(path).join(resource)),
                );
            }
            paths.push(resource.to_owned());
        }
        paths
    }
}

fn literal(kind: &str, lang: &str, body: String) -> Vec<Block> {
    match kind {
        "src" if !lang.is_empty() => {
            vec![Block::code_block(
                Attr::new("", vec![weavon_core::shared::text_from(lang)], vec![]),
                weavon_core::shared::text_owned(body),
            )]
        }
        "src" | "example" => vec![Block::code_block(
            Attr::default(),
            weavon_core::shared::text_owned(body),
        )],
        "export" => vec![Block::raw_block(
            Format::new(lang),
            weavon_core::shared::text_owned(body),
        )],
        _ => Vec::new(),
    }
}

fn select_lines<'a>(slice: &'a str, start: &str, end: &str) -> &'a str {
    let start = start.parse::<usize>().unwrap_or(1).saturating_sub(1);
    let end = weavon_data::parse_usize(end).map(|line| line.saturating_sub(1));
    let mut offsets = std::iter::once(0).chain(slice.match_indices('\n').map(|(pos, _)| pos + 1));
    let start_pos = offsets.nth(start).unwrap_or(slice.len());
    let end_pos = end.map_or(slice.len(), |end| {
        if end <= start {
            start_pos
        } else {
            offsets.nth(end - start - 1).unwrap_or(slice.len())
        }
    });
    slice.get(start_pos..end_pos).unwrap_or_default()
}

impl Parser<'_> {
    /// In Pandoc, the last line of a file without a final newline cannot start
    /// or continue a list item. It becomes a separate plain block.
    fn included_blocks(
        &mut self,
        lines: &[&str],
        unterminated: bool,
        depth: usize,
        select: bool,
    ) -> Result<Vec<Block>> {
        let fancy = self.enabled(Extension::FancyLists);
        if unterminated
            && let Some((&last, head)) = lines.split_last()
            && !last.trim().is_empty()
            && {
                let boundaries = Boundaries::new(lines);
                let in_note = lines
                    .iter()
                    .rposition(|line| note_definition(line).is_some())
                    .is_some_and(|start| boundaries.note_end(lines, start, fancy) >= lines.len());
                !in_note && !boundaries.closes_opaque_block(head.len())
            }
        {
            let item = marker(last, fancy).is_some();
            if (item || last.starts_with([' ', '\t'])) && !keyword_reads_to_end_of_input(last) {
                let mut blocks = self.source_blocks(head, depth, select, false, None, false)?;
                if item || blocks.last().is_some_and(is_list_block) {
                    let text = self.inlines(last.trim(), depth + 1)?;
                    blocks.push(Block::Plain(text));
                    return Ok(blocks);
                }
            }
        }
        self.source_blocks(lines, depth, select, true, None, false)
    }
}

/// Pandoc reads a keyword line or a headline up to its newline. At the end of
/// a file without a final newline the read fails, and so does the include.
fn needs_newline(line: &str) -> bool {
    heading(line).is_some()
        || (line.trim_start().starts_with("#+") && !keyword_reads_to_end_of_input(line))
}

fn keyword_reads_to_end_of_input(line: &str) -> bool {
    let Some((name, value)) = line
        .trim_start()
        .strip_prefix("#+")
        .and_then(|keyword| keyword.split_once(':'))
    else {
        return false;
    };
    name.eq_ignore_ascii_case("options")
        || ((name.eq_ignore_ascii_case("macro") || name.eq_ignore_ascii_case("link"))
            && !value.trim().is_empty())
}

fn normalized(path: &Path) -> String {
    let mut parts = std::path::PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if parts.file_name().is_some_and(|name| name != "..") => {
                parts.pop();
            }
            Component::ParentDir if parts.has_root() => {}
            _ => parts.push(part),
        }
    }
    parts.to_string_lossy().into_owned()
}
