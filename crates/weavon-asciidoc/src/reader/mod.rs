use weavon_ast::slicing::EditExt as _;
use weavon_core::shared::IntoText as _;

mod attrs;
mod blocks;
mod inlines;
mod tables;

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use crate::CrateResult as Result;
use weavon_ast::{Attr, Block, Inline, Meta, MetaValue, Pandoc, Target, Text};
use weavon_core::{Context, Error, LogMessage, Reader, ReaderOptions, SourcePos, Sources};

use crate::limit;

#[cfg(test)]
thread_local! {
    pub(super) static DEFINITION_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn read(
    sources: &Sources,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let source_bytes = sources
        .0
        .iter()
        .try_fold(0_u64, |sum, source| {
            sum.checked_add(source.text.len() as u64)
        })
        .ok_or_else(|| limit("input size"))?;
    let expansion = expansion_allowance(source_bytes, context.limits.max_input_size);
    let mut state = State {
        remaining: context
            .limits
            .max_input_size
            .checked_sub(source_bytes)
            .ok_or_else(|| limit("input size"))?,
        expansion,
        expansion_allowance: expansion,
        input_bytes: source_bytes,
        meta: Meta::default(),
        source_name: "",
        context,
        options,
        attributes: HashMap::new(),
        labels: Vec::new(),
        notes: Vec::new(),
        includes: Vec::new(),
        ids: HashSet::new(),
        suffixes: HashMap::new(),
        sections: Vec::new(),
        headings: Vec::new(),
        header_chars: 0,
    };
    let mut document = Pandoc::default();
    for (index, source) in sources.0.iter().enumerate() {
        state.source_name = &source.name;
        let path = Path::new(&source.name);
        let key = include_key(path);
        state.includes.push(key);
        let mut lines: Vec<_> = source.text.lines().collect();
        if let Some(first) = lines.first_mut() {
            *first = first.trim_start_matches('\u{feff}');
        }
        let start = if index == 0 { state.header(&lines)? } else { 0 };
        state.header_chars = lines
            .get(..start)
            .unwrap_or_default()
            .iter()
            .map(|line| line.chars().count() + 1)
            .sum();
        document.blocks.extend(state.blocks(
            lines.get(start..).unwrap_or_default(),
            path,
            0,
            blocks::Sections::Top,
        )?);
        state.includes.pop();
    }
    document.meta = std::mem::take(&mut state.meta);
    state.resolve(&mut document)?;
    Ok(document)
}

struct State<'a> {
    context: &'a mut Context,
    options: &'a ReaderOptions,
    attributes: HashMap<String, String>,
    labels: Vec<(Text, (Vec<Inline>, u64))>,
    notes: Vec<(Text, (Vec<Inline>, u64))>,
    includes: Vec<PathBuf>,
    ids: HashSet<String>,
    suffixes: HashMap<String, usize>,
    sections: Vec<usize>,
    headings: Vec<(usize, String, bool, String)>,
    header_chars: usize,
    source_name: &'a str,
    meta: Meta,
    input_bytes: u64,
    expansion_allowance: u64,
    remaining: u64,
    expansion: u64,
}

impl State<'_> {
    fn depth(&self, depth: usize) -> Result<()> {
        if depth > self.context.limits.max_nesting_depth {
            return Err(crate::BoxError::from(limit("nesting depth")));
        }
        Ok(())
    }

    fn charge(&mut self, size: u64) -> Result<()> {
        self.expansion = self
            .expansion
            .checked_sub(size)
            .ok_or_else(|| limit("reference expansion"))?;
        Ok(())
    }

    fn header(&mut self, lines: &[&str]) -> Result<usize> {
        let mut i = 0;
        while lines.get(i).is_some_and(|line| {
            line.trim().is_empty() || line.starts_with("//") && !line.starts_with("////")
        }) {
            i += 1;
        }
        if let Some(title) = lines
            .get(i)
            .and_then(|line| line.strip_prefix("= ").or_else(|| line.strip_prefix("# ")))
        {
            let title = self.inlines(title, 0)?;
            self.meta.insert("title", MetaValue::MetaInlines(title));
            i += 1;
            if let Some(authors) = lines
                .get(i)
                .filter(|line| !line.trim().is_empty() && !line.starts_with([':', '=', '[']))
            {
                let mut values = Vec::new();
                for author in authors.split(';') {
                    let (name, email) = author
                        .trim()
                        .split_once(" <")
                        .unwrap_or((author.trim(), ""));
                    let mut name = self.inlines(name, 0)?;
                    if let Some(email) = email.strip_suffix('>') {
                        name.extend([
                            Inline::Space,
                            Inline::Str(weavon_core::shared::text_from("(")),
                            Inline::link(
                                Attr::default(),
                                vec![Inline::Str(weavon_core::shared::text_from(email))],
                                Target::new(weavon_ast::join_text!("mailto:", email), ""),
                            ),
                            Inline::Str(weavon_core::shared::text_from(")")),
                        ]);
                    }
                    values.push(MetaValue::MetaInlines(name));
                }
                self.meta.insert("author", MetaValue::MetaList(values));
                i += 1;
                if let Some((version, date, remark)) = lines.get(i).and_then(|line| revision(line))
                {
                    self.meta.insert(
                        "version",
                        MetaValue::MetaString(weavon_core::shared::text_from(version)),
                    );
                    if !date.is_empty() {
                        self.meta.insert(
                            "date",
                            MetaValue::MetaString(weavon_core::shared::text_from(date)),
                        );
                    }
                    if let Some(remark) = remark {
                        self.meta.insert(
                            "remark",
                            MetaValue::MetaString(weavon_core::shared::text_from(remark)),
                        );
                    }
                    i += 1;
                }
            }
        }
        while let Some(line) = lines.get(i) {
            if line.starts_with("//") && !line.starts_with("////") {
                i += 1;
                continue;
            }
            if !self.attribute_entry(lines, &mut i) {
                break;
            }
        }
        Ok(i)
    }

    fn attribute_entry(&mut self, lines: &[&str], i: &mut usize) -> bool {
        let Some((key, value)) = lines.get(*i).and_then(|line| attrs::entry(line)) else {
            return false;
        };
        let mut value = value.to_owned();
        *i += 1;
        while let Some(prefix) = value.strip_suffix(" \\") {
            let Some(next) = lines.get(*i) else { break };
            let truncate = prefix.len();
            value.truncate_at(truncate);
            value.push(' ');
            value.push_str(next.trim());
            *i += 1;
        }
        self.attributes.insert(key.into(), value.clone());
        if key != "stem" {
            self.meta.insert(
                key,
                if value.is_empty() {
                    MetaValue::MetaBool(true)
                } else {
                    MetaValue::MetaString(value.into())
                },
            );
        }
        true
    }

    fn html(&mut self, text: &str, depth: usize) -> Result<Vec<Block>> {
        let Some(Reader::Text(reader)) = weavon_html_reader::reader("html") else {
            return Err(crate::BoxError::from(Error::Parse(
                weavon_core::shared::text_from("Missing HTML reader"),
            )));
        };
        let mut options = self.options.clone();
        for ext in [
            weavon_core::Extension::RawHtml,
            weavon_core::Extension::NativeDivs,
            weavon_core::Extension::NativeSpans,
        ] {
            options.extensions.disable(ext);
        }
        options.extensions.enable(weavon_core::Extension::RawHtml);
        self.depth(depth)?;
        let max_depth = self.context.limits.max_nesting_depth;
        self.context.limits.max_nesting_depth = max_depth - depth;
        let result = reader.read(&Sources::from_text(text), &options, self.context);
        self.context.limits.max_nesting_depth = max_depth;
        Ok(result?.blocks)
    }

    fn include(&mut self, target: &str, parent: &Path) -> Result<Option<(PathBuf, String)>> {
        let base = parent.parent().unwrap_or(Path::new(""));
        let joined = if base.as_os_str().is_empty()
            || target.starts_with('/')
            || Path::new(target).is_absolute()
        {
            target.to_owned()
        } else {
            let base_str = base.to_string_lossy();
            let sep = if base_str.contains('\\') && !base_str.contains('/') {
                "\\"
            } else {
                "/"
            };
            format!("{}{sep}{target}", base_str.trim_end_matches(['/', '\\']))
        };
        let path = PathBuf::from(&joined);
        let display = joined.as_str();
        if self.context.host().is_sandboxed() {
            return Err(crate::BoxError::from(Error::ResourceNotFound(
                display.into_text(),
            )));
        }
        if self.includes.contains(&include_key(&path)) {
            self.context.report(LogMessage::CouldNotLoadIncludeFile(
                display.into_text(),
                SourcePos::default(),
            ));
            return Ok(None);
        }
        let max = self.remaining.min(self.context.limits.max_resource_size);
        let bytes = self
            .context
            .host()
            .read_file_limited(display, usize::try_from(max).unwrap_or(usize::MAX))
            .map_err(|err| {
                if err.kind() == std::io::ErrorKind::FileTooLarge {
                    limit("input size")
                } else {
                    weavon_core::error::io_error(display, "withBinaryFile", &err)
                }
            })?;
        self.remaining = self
            .remaining
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| limit("input size"))?;
        self.input_bytes += bytes.len() as u64;
        let allowance = expansion_allowance(self.input_bytes, self.context.limits.max_input_size);
        self.expansion += allowance - self.expansion_allowance;
        self.expansion_allowance = allowance;
        Ok(Some((path, String::from_utf8_lossy(&bytes).into_owned())))
    }
}

fn include_key(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir if result.file_name().is_some_and(|part| part != "..") => {
                result.pop();
            }
            _ => result.push(component),
        }
    }
    result
}

fn expansion_allowance(input_bytes: u64, max_input_size: u64) -> u64 {
    // Allow for the memory cost of AST nodes in copied content.
    input_bytes.saturating_mul(32).min(max_input_size)
}

/// Reads a revision line: `v1.0, 2024-01-02: remark`, or `v1.0` alone.
/// A comma and a colon must have a space or the line end after them, and the
/// version has no comma. A colon gives a remark, also an empty one.
fn revision(line: &str) -> Option<(&str, &str, Option<&str>)> {
    if line.starts_with([':', '=', '[', '/']) {
        return None;
    }
    let Some((version, rest)) = line.split_once(',') else {
        return Some((line.strip_prefix('v')?.trim(), "", None));
    };
    let version = version.trim().trim_start_matches('v');
    let rest = rest.strip_prefix(' ')?;
    let (date, remark) = match rest.split_once(':') {
        Some((date, remark)) if remark.is_empty() || remark.starts_with(' ') => {
            (date, Some(remark.trim()))
        }
        Some(_) => return None,
        None => (rest, None),
    };
    let date = date.trim();
    (!version.is_empty() && !date.is_empty()).then_some((version, date, remark))
}
