use weavon_ast::slicing::EditExt as _;

mod lists;

use crate::CrateResult as Result;
use weavon_ast::{Attr, Block, Caption, Format, Inline, MathType, Meta, MetaValue, Pandoc};
use weavon_core::shared::{IdentifierSet, auto_identifier};
use weavon_core::{Context, Error, ReaderOptions, Sources};
use weavon_core::{Extension, Extensions};

use crate::inline::behavior_switch;
use crate::scan::{Region, Scan, Tag, attrs, line_end};
use crate::{Wiki, depth_error};
use lists::list_start;

type ParsedBlock = Option<(Option<Block>, usize)>;

pub(crate) fn read(
    wiki: Wiki,
    sources: &Sources,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let size = sources.0.iter().try_fold(0u64, |total, source| {
        total.checked_add(u64::try_from(source.text.len()).ok()?)
    });
    if size.is_none_or(|size| size > context.limits.max_input_size) {
        return Err(crate::BoxError::from(crate::parse_err(
            "Wiki input size limit exceeded",
        )));
    }
    let mut parser = Parser {
        wiki,
        extensions: options.extensions,
        limit: context.limits.max_nesting_depth,
        cells_left: context.limits.max_table_cells,
        external_count: 0,
        notoc: false,
        categories: Vec::new(),
        ids: IdentifierSet::new(),
        source: "",
        name: "",
    };
    let mut blocks = Vec::new();
    for source in &sources.0 {
        parser.source = &source.text;
        parser.name = &source.name;
        blocks.extend(parser.blocks(&source.text, 0)?);
    }
    if !parser.categories.is_empty() {
        let mut categories = Vec::new();
        for node in parser.categories {
            if !categories.is_empty() {
                categories.push(Inline::Space);
            }
            categories.push(node);
        }
        blocks.push(Block::Para(categories));
    }
    let mut meta = Meta::default();
    if parser.notoc {
        meta.insert("notoc", MetaValue::MetaBool(true));
    }
    Ok(Pandoc { meta, blocks })
}

pub(crate) struct Parser<'a> {
    pub(crate) wiki: Wiki,
    pub(crate) limit: usize,
    pub(crate) cells_left: usize,
    pub(crate) external_count: usize,
    pub(crate) notoc: bool,
    pub(crate) categories: Vec<Inline>,
    extensions: Extensions,
    ids: IdentifierSet,
    source: &'a str,
    name: &'a str,
}

impl Parser<'_> {
    pub(crate) fn enabled(&self, extension: Extension) -> bool {
        self.extensions.contains(extension)
    }

    pub(crate) fn depth(&self, depth: usize) -> Result<()> {
        if depth > self.limit {
            Err(crate::BoxError::from(depth_error()))
        } else {
            Ok(())
        }
    }

    pub(crate) fn ref_error(&self, fragment: &str, at: usize) -> Error {
        self.unexpected(fragment, at, r#"(TagClose "ref","</ref>")"#)
    }

    pub(crate) fn unexpected(&self, fragment: &str, at: usize, token: &str) -> Error {
        let source_at = (fragment.as_ptr() as usize)
            .checked_sub(self.source.as_ptr() as usize)
            .and_then(|start| start.checked_add(at))
            .filter(|&end| end <= self.source.len() && self.source.is_char_boundary(end));
        let (text, end) = source_at.map_or((fragment, at), |end| (self.source, end));
        let start = weavon_core::shared::str_to(text, end)
            .rfind('\n')
            .map_or(0, |start| start + 1);
        let line = weavon_core::shared::str_to(text, start)
            .bytes()
            .filter(|&c| c == b'\n')
            .count()
            + 1;
        let column = weavon_core::shared::str_range(text, start, end)
            .chars()
            .fold(1, |column, ch| {
                if ch == '\t' {
                    column + 8 - (column - 1) % 8
                } else {
                    column + 1
                }
            });
        let name = if self.name.is_empty() {
            String::new()
        } else {
            weavon_data::debug_str_suffix(self.name, " ")
        };
        let content = weavon_core::shared::str_range(text, start, line_end(text, end));
        Error::Parse(weavon_core::shared::text_owned(weavon_data::concat_slices(
            &[
                "Error at ",
                &name,
                "(line ",
                &weavon_data::usize_str(line),
                ", column ",
                &weavon_data::i64_str((column) as i64),
                "):\nunexpected ",
                token,
                "\n",
                content,
                "\n",
                &(" ".repeat(column - 1) + "^"),
            ],
        )))
    }

    pub(crate) fn blocks(&mut self, text: &str, depth: usize) -> Result<Vec<Block>> {
        self.depth(depth)?;
        let scan = Scan::new(text, self.wiki);
        self.block_range(&scan, 0, text.len(), depth)
    }

    pub(crate) fn block_range(
        &mut self,
        scan: &Scan<'_>,
        start: usize,
        end: usize,
        depth: usize,
    ) -> Result<Vec<Block>> {
        self.depth(depth)?;
        let mut blocks = Vec::new();
        let mut at = start;
        let mut line_end_at = line_end(scan.text, at).min(end);
        while at < end {
            if at > line_end_at {
                line_end_at = line_end(scan.text, at).min(end);
            }
            let new_line =
                at == start || scan.text.as_bytes().get(at - 1).copied().unwrap_or(0) == b'\n';
            let line =
                weavon_core::shared::str_range(scan.text, at, line_end_at).trim_end_matches('\r');
            let trim = line.trim_start();
            let first = at + line.len() - trim.len();
            let after = line_end_at.saturating_add(1).min(end);
            if trim.is_empty() || self.wiki == Wiki::Media && behavior_switch(trim) == Some(trim) {
                self.notoc |= self.wiki == Wiki::Media && trim == "__NOTOC__";
                at = after;
                continue;
            }
            if self.wiki == Wiki::Media
                && let Some(&close) = scan.tables.get(&first).filter(|&&close| close < end)
            {
                if let Some(table) = self.media_table(scan, first, line_end_at, close, depth + 1)? {
                    blocks.push(table);
                }
                at = close + 2;
                continue;
            }
            if self.wiki == Wiki::Media
                && line.starts_with(':')
                && let Some((block, next)) = self.display_math(scan, at, end)
            {
                blocks.push(block);
                at = next;
                continue;
            }
            if (self.wiki != Wiki::Media || at == first || !trim.starts_with("{{"))
                && let Some((block, next)) = self.special_block(scan, first, end, depth)?
            {
                if let Some(block) = block {
                    blocks.push(block);
                }
                at = next;
                continue;
            }
            if let Some(next) =
                self.regular_block(scan, &mut blocks, at, line_end_at, end, depth, new_line)?
            {
                at = next;
            } else {
                at = self.paragraph(scan, &mut blocks, at, end, depth)?;
            }
        }
        Ok(blocks)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the scan, the blocks and the line offsets are separate inputs"
    )]
    fn regular_block(
        &mut self,
        scan: &Scan<'_>,
        blocks: &mut Vec<Block>,
        at: usize,
        line_end_at: usize,
        end: usize,
        depth: usize,
        new_line: bool,
    ) -> Result<Option<usize>> {
        let line =
            weavon_core::shared::str_range(scan.text, at, line_end_at).trim_end_matches('\r');
        let trim = line.trim_start();
        let after = line_end_at.saturating_add(1).min(end);
        let next_at;
        if let Some((level, label)) = heading(self.wiki, line) {
            blocks.push(self.header(scan, at, line, level, label, depth)?);
            next_at = after;
        } else if trim.trim_end().bytes().all(|c| c == b'-') && trim.trim_end().len() >= 4 {
            blocks.push(Block::HorizontalRule);
            next_at = after;
        } else if self.wiki != Wiki::Media && pipe_start(self.wiki, trim) {
            if let Some((block, next)) = self.pipe_table(scan, at, end, depth + 1)? {
                blocks.push(block);
                next_at = next;
            } else {
                let content = self.inlines(scan, at, line_end_at, depth)?;
                append_paragraph(self.wiki, blocks, content);
                next_at = after;
            }
        } else if new_line && let Some(marker) = list_start(self.wiki, line) {
            let (lists, next) = self.lists(scan, at, end, depth, marker);
            blocks.extend(lists?);
            next_at = next;
        } else if self.wiki == Wiki::Media
            && (line.starts_with(':') || new_line && line.starts_with(';'))
        {
            let (block, next) = self.definitions(scan, at, end, depth + 1)?;
            blocks.push(block);
            next_at = next;
        } else if self.wiki == Wiki::Doku
            && line.starts_with('>')
            && let Some((block, next)) = self.doku_quote(scan, at, end, depth + 1)?
        {
            blocks.push(block);
            next_at = next;
        } else if new_line
            && line.starts_with(' ')
            && (self.wiki == Wiki::Media || self.wiki == Wiki::Doku && line.starts_with("  "))
        {
            let (block, next) = self.indented(scan, at, end, depth)?;
            blocks.push(block);
            next_at = next;
        } else {
            return Ok(None);
        }
        Ok(Some(next_at))
    }

    fn paragraph(
        &mut self,
        scan: &Scan<'_>,
        blocks: &mut Vec<Block>,
        at: usize,
        end: usize,
        depth: usize,
    ) -> Result<usize> {
        let mut stop = self.paragraph_line(scan, at, end);
        while stop < end && scan.text.as_bytes().get(stop).copied().unwrap_or(0) == b'\n' {
            let next = stop + 1;
            let next_end = line_end(scan.text, next).min(end);
            let line = weavon_core::shared::str_range(scan.text, next, next_end);
            if self.block_start(scan, next, end, line) {
                break;
            }
            stop = self.paragraph_line(scan, next, end);
        }
        let content = self.inlines(scan, at, stop, depth)?;
        append_paragraph(self.wiki, blocks, content);
        Ok(if scan.text.as_bytes().get(stop) == Some(&b'\n') {
            (stop + 1).min(end)
        } else {
            stop
        })
    }

    fn header(
        &mut self,
        scan: &Scan<'_>,
        at: usize,
        line: &str,
        level: i64,
        label: &str,
        depth: usize,
    ) -> Result<Block> {
        let start = at + (label.as_ptr() as usize - line.as_ptr() as usize);
        let content = if self.wiki == Wiki::Creole {
            vec![Inline::Str(weavon_core::shared::text_from(label))]
        } else {
            self.inlines(scan, start, start + label.len(), depth)?
        };
        let mut attr = Attr::default();
        if self.enabled(Extension::AutoIdentifiers) {
            let base = auto_identifier(&content, self.extensions);
            let base = if base.is_empty() { "section" } else { &base };
            attr.id = self.ids.unique(base);
            if self.wiki == Wiki::Media {
                attr.id = attr.id.replace('-', "_").into();
            }
        }
        Ok(Block::header(level, attr, content))
    }

    fn paragraph_line(&self, scan: &Scan<'_>, start: usize, end: usize) -> usize {
        if !matches!(self.wiki, Wiki::Media | Wiki::Doku) {
            return self.logical_line(scan, start, end);
        }
        let mut at = start;
        while at < end && scan.text.as_bytes().get(at).copied().unwrap_or(0) != b'\n' {
            if at > start
                && scan.tags.get(&at).is_some_and(|tag| {
                    if self.wiki == Wiki::Doku {
                        return !tag.close
                            && matches!(tag.name, "code" | "file")
                            && scan.region(at, end).is_some();
                    }
                    is_raw_block_tag(tag.name)
                        || tag.name.eq_ignore_ascii_case("p")
                        || tag.name.eq_ignore_ascii_case("gallery")
                        || is_code_block_tag(tag.name)
                        || tag.close && tag.name.eq_ignore_ascii_case("blockquote")
                        || !tag.close
                            && tag.name.eq_ignore_ascii_case("blockquote")
                            && scan.region(at, end).is_some()
                })
            {
                break;
            }
            at = scan.skip(at, end);
        }
        at
    }

    pub(crate) fn logical_line(&self, scan: &Scan<'_>, start: usize, end: usize) -> usize {
        let mut at = start;
        while at < end && scan.text.as_bytes().get(at).copied().unwrap_or(0) != b'\n' {
            at = scan.skip(at, end);
        }
        at
    }

    fn block_start(&self, scan: &Scan<'_>, at: usize, end: usize, line: &str) -> bool {
        let trim = line.trim();
        let first = at + line.len() - line.trim_start().len();
        if trim.is_empty()
            || heading(self.wiki, line).is_some()
            || list_start(self.wiki, line).is_some()
            || (trim.len() >= 4 && trim.bytes().all(|c| c == b'-'))
            || (self.wiki != Wiki::Media && pipe_start(self.wiki, trim))
        {
            return true;
        }
        match self.wiki {
            Wiki::Media => {
                (line.starts_with([';', ':'])
                    || line.starts_with(' ') && !line.starts_with(" <!--"))
                    || scan.tables.contains_key(&first)
                    || scan.tags.get(&first).is_some_and(|tag| {
                        weavon_ast::is_name!(
                            tag.name.to_ascii_lowercase().as_str(),
                            "blockquote"
                                | "div"
                                | "pre"
                                | "source"
                                | "syntaxhighlight"
                                | "p"
                                | "references"
                                | "gallery"
                                | "ol"
                                | "ul"
                        )
                    })
            }
            Wiki::Doku => {
                quote_marker(line).is_some()
                    || line.starts_with("  ")
                    || scan.tags.get(&first).is_some_and(|tag| {
                        weavon_ast::is_name!(tag.name, "code" | "file" | "HTML" | "PHP")
                    })
            }
            Wiki::Jira => {
                line.starts_with("bq.")
                    || scan.region(first, end).is_some()
                        && ["{code", "{noformat", "{quote", "{panel", "{color:"]
                            .iter()
                            .any(|mark| line.starts_with(mark))
            }
            Wiki::Creole => trim == "{{{" && scan.region(first, end).is_some(),
        }
    }

    fn special_block(
        &mut self,
        scan: &Scan<'_>,
        at: usize,
        end: usize,
        depth: usize,
    ) -> Result<ParsedBlock> {
        let tail = weavon_core::shared::str_range(scan.text, at, end);
        let region = scan.region(at, end);
        if self.wiki == Wiki::Media {
            if tail.starts_with("<!--")
                && let Some(r) = region
            {
                let eol = line_end(scan.text, r.end).min(end);
                if weavon_core::shared::str_range(scan.text, r.end, eol)
                    .trim()
                    .is_empty()
                {
                    return Ok(Some((None, r.end)));
                }
            }
            if tail.starts_with("{{")
                && !tail.starts_with("{{{")
                && let Some(r) = region
            {
                return Ok(Some((
                    Some(Block::raw_block(
                        Format(weavon_core::shared::text_from("mediawiki")),
                        weavon_core::shared::text_from(weavon_core::shared::str_range(
                            scan.text, at, r.end,
                        )),
                    )),
                    r.end,
                )));
            }
        }
        if self.wiki == Wiki::Creole
            && tail.starts_with("{{{\n")
            && let Some(r) = region
        {
            let body = weavon_core::shared::str_range(scan.text, r.body + 1, r.close);
            let text = body.strip_suffix('\n').unwrap_or(body);
            return Ok(Some((
                Some(Block::code_block(
                    Attr::default(),
                    weavon_core::shared::text_from(text),
                )),
                r.end,
            )));
        }
        if self.wiki == Wiki::Jira {
            return self.jira_block(scan, at, end, depth, region);
        }
        if matches!(self.wiki, Wiki::Media | Wiki::Doku)
            && let Some(tag) = scan.tags.get(&at)
        {
            return self.tag_block(scan, at, depth, *tag, region);
        }
        Ok(None)
    }

    fn jira_block(
        &mut self,
        scan: &Scan<'_>,
        at: usize,
        end: usize,
        depth: usize,
        region: Option<Region>,
    ) -> Result<ParsedBlock> {
        let tail = weavon_core::shared::str_range(scan.text, at, end);
        if let Some(body) = tail.strip_prefix("bq. ") {
            let stop = line_end(scan.text, at).min(end);
            let content = self.inlines(scan, at + 4, stop, depth + 1)?;
            return Ok(Some((
                Some(Block::BlockQuote(vec![Block::Para(content)])),
                stop.min(at + 4 + body.len()),
            )));
        }
        if let Some(r) = region
            && tail.starts_with('{')
        {
            let spec = weavon_core::shared::str_range(scan.text, at + 1, r.body - 1);
            let (name, args) = spec.split_once(':').unwrap_or((spec, ""));
            let body = weavon_core::shared::str_range(scan.text, r.body, r.close);
            let block = match name {
                "code" | "noformat" => {
                    let mut attr = Attr::default();
                    if name == "code" {
                        attr.classes.push(weavon_core::shared::text_from("java"));
                    }
                    for (index, part) in args.split('|').enumerate() {
                        if let Some((key, value)) = part.split_once('=') {
                            attr.attributes.push((
                                weavon_core::shared::text_from(key),
                                weavon_core::shared::text_from(value),
                            ));
                        } else if index == 0 && !part.is_empty() {
                            attr.classes = vec![weavon_core::shared::text_from(part)];
                        }
                    }
                    Block::code_block(
                        attr,
                        weavon_core::shared::text_from(body.strip_prefix('\n').unwrap_or(body)),
                    )
                }
                "quote" => Block::BlockQuote(self.block_range(scan, r.body, r.close, depth + 1)?),
                "panel" => {
                    let mut attr =
                        Attr::new("", vec![weavon_core::shared::text_from("panel")], vec![]);
                    let mut title = None;
                    for (key, value) in args.split('|').filter_map(|arg| arg.split_once('=')) {
                        if key == "title" {
                            title = Some(value);
                        } else {
                            attr.attributes.push((
                                weavon_core::shared::text_from(key),
                                weavon_core::shared::text_from(value),
                            ));
                        }
                    }
                    let mut blocks = self.block_range(scan, r.body, r.close, depth + 1)?;
                    if let Some(title) = title {
                        let title_scan = Scan::new(title, self.wiki);
                        let title = self.inlines(&title_scan, 0, title.len(), depth + 1)?;
                        blocks.insert_at(
                            0,
                            Block::div(
                                Attr::new(
                                    "",
                                    vec![weavon_core::shared::text_from("panelheader")],
                                    vec![],
                                ),
                                vec![Block::Plain(vec![Inline::Strong(title)])],
                            ),
                        );
                    }
                    Block::div(attr, blocks)
                }
                "color" if body.starts_with('\n') => {
                    let mut blocks = self.block_range(scan, r.body, r.close, depth + 1)?;
                    if let Some(Block::Para(inlines)) = blocks.first_mut() {
                        inlines.insert(0, Inline::LineBreak);
                    }
                    Block::div(
                        Attr::new(
                            "",
                            vec![],
                            vec![(
                                weavon_core::shared::text_from("color"),
                                weavon_core::shared::text_from(args),
                            )],
                        ),
                        blocks,
                    )
                }
                _ => return Ok(None),
            };
            return Ok(Some((Some(block), r.end)));
        }
        Ok(None)
    }

    fn tag_block(
        &mut self,
        scan: &Scan<'_>,
        at: usize,
        depth: usize,
        tag: Tag<'_>,
        region: Option<Region>,
    ) -> Result<ParsedBlock> {
        let name = tag.name.to_ascii_lowercase();
        if self.wiki == Wiki::Media && matches!(name.as_str(), "p" | "gallery") {
            return Ok(Some((None, tag.end)));
        }
        if self.wiki == Wiki::Media
            && (is_raw_block_tag(&name)
                || tag.close && (is_code_block_tag(&name) || name == "blockquote"))
        {
            return Ok(Some((
                Some(Block::raw_block(
                    Format(weavon_core::shared::text_from("html")),
                    weavon_core::shared::text_from(weavon_core::shared::str_range(
                        scan.text, at, tag.end,
                    )),
                )),
                tag.end,
            )));
        }
        if !tag.close
            && let Some(r) = region
        {
            let body = weavon_core::shared::str_range(scan.text, r.body, r.close);
            let block = if self.wiki == Wiki::Media {
                weavon_ast::match_name! { name.as_str(),
                    "pre" | "source" | "syntaxhighlight" | "haskell" => {
                        let tags = attrs(tag.attrs);
                        let mut attr = Attr::default();
                        if let Some(lang) = tags
                            .get("lang")
                            .or((name == "haskell").then_some("haskell"))
                        {
                            attr.classes.push(weavon_core::shared::text_from(lang));
                        }
                        if tags.get("line").is_some() {
                            attr.classes
                                .push(weavon_core::shared::text_from("numberLines"));
                        }
                        if let Some(start) = tags.get("start") {
                            attr.attributes.push((
                                weavon_core::shared::text_from("startFrom"),
                                weavon_core::shared::text_from(start),
                            ));
                        }
                        Block::code_block(
                            attr,
                            weavon_core::shared::text_from(body.trim_matches('\n')),
                        )
                    },
                    "blockquote" => {
                        Block::BlockQuote(self.block_range(scan, r.body, r.close, depth + 1)?)
                    },
                    "ol" | "ul" => {
                        self.html_list(scan, r.body, r.close, depth + 1, &name, tag.attrs)?
                    },
                    _ => return Ok(None),
                }
            } else {
                match name.as_str() {
                    "code" | "file" => {
                        let mut attr = Attr::default();
                        if let Some(lang) = tag.attrs.split_whitespace().next() {
                            attr.classes.push(weavon_core::shared::text_from(lang));
                        }
                        Block::code_block(
                            attr,
                            weavon_core::shared::text_from(body.strip_prefix('\n').unwrap_or(body)),
                        )
                    }
                    "php" if tag.name == "PHP" => Block::raw_block(
                        Format(weavon_core::shared::text_from("html")),
                        crate::inline::php(body).into(),
                    ),
                    "html" if tag.name == "HTML" => Block::raw_block(
                        Format(weavon_core::shared::text_from("html")),
                        weavon_core::shared::text_from(body),
                    ),
                    _ => return Ok(None),
                }
            };
            return Ok(Some((Some(block), r.end)));
        }
        Ok(None)
    }

    fn indented(
        &mut self,
        scan: &Scan<'_>,
        start: usize,
        end: usize,
        depth: usize,
    ) -> Result<(Block, usize)> {
        let mut at = start;
        let mut lines = Vec::new();
        let prefix = if self.wiki == Wiki::Media { " " } else { "  " };
        while at < end {
            let stop = self.logical_line(scan, at, end);
            let Some(line) =
                weavon_core::shared::str_range(scan.text, at, stop).strip_prefix(prefix)
            else {
                break;
            };
            if line.trim().is_empty() {
                break;
            }
            lines.push((at + prefix.len(), stop));
            at = stop.saturating_add(1).min(end);
        }
        let block = if self.wiki == Wiki::Doku {
            let mut text = String::new();
            for (start, end) in lines {
                text.push_str(weavon_core::shared::str_range(scan.text, start, end));
                text.push('\n');
            }
            Block::code_block(Attr::default(), text.into())
        } else {
            let mut items = Vec::new();
            for (start, end) in lines {
                if !items.is_empty() {
                    items.push(Inline::LineBreak);
                }
                items.extend(self.preformatted_line(scan, start, end, depth)?);
            }
            Block::Para(items)
        };
        if at == start {
            at = line_end(scan.text, at).saturating_add(1).min(end);
        }
        Ok((block, at))
    }

    fn display_math(&self, scan: &Scan<'_>, at: usize, end: usize) -> Option<(Block, usize)> {
        let tail = weavon_core::shared::str_range(scan.text, at, end);
        let body = tail.trim_start_matches(':');
        let start = end - body.len();
        let tag = scan.tags.get(&start)?;
        if !tag.name.eq_ignore_ascii_case("math") {
            return None;
        }
        let region = scan.region(start, end)?;
        let text = weavon_core::shared::str_range(scan.text, region.body, region.close).trim();
        Some((
            Block::Para(vec![Inline::Math(
                MathType::DisplayMath,
                weavon_core::shared::text_from(text),
            )]),
            region.end,
        ))
    }

    fn doku_quote(
        &mut self,
        scan: &Scan<'_>,
        start: usize,
        end: usize,
        depth: usize,
    ) -> Result<Option<(Block, usize)>> {
        let mut blank = scan.empty_line(start, end);
        let mut delimiters = self.quote_delimiters(scan, start, blank, end);
        let mut lines = Vec::new();
        let mut at = start;
        while let Some((level, text)) =
            quote_marker(weavon_core::shared::str_range(scan.text, at, blank))
        {
            let text = at + text;
            let depth = depth + level - 1;
            if scan
                .tags
                .get(&text)
                .is_some_and(|tag| matches!(tag.name, "code" | "file"))
                && let Some((Some(block), next)) = self.special_block(scan, text, end, depth)?
            {
                lines.push((level, QuoteLine::Code(block)));
                if scan.text.as_bytes().get(next) != Some(&b'\n') {
                    at = next;
                    break;
                }
                at = next + 1;
            } else {
                let (inlines, stop) =
                    self.quote_inlines(scan, text, blank, end, depth, &delimiters)?;
                if stop < end && scan.text.as_bytes().get(stop) != Some(&b'\n') {
                    break;
                }
                lines.push((level, QuoteLine::Text(inlines)));
                at = (stop + 1).min(end);
            }
            if at > blank {
                blank = scan.empty_line(at, end);
                delimiters = self.quote_delimiters(scan, at, blank, end);
            }
        }
        if lines.is_empty() {
            return Ok(None);
        }
        Ok(Some((self.quote_levels(lines, depth)?, at)))
    }

    /// Nests the quote lines by level. Lines of one level join with line
    /// breaks, and a code block drops the text lines before it, as in Pandoc.
    fn quote_levels(&self, lines: Vec<(usize, QuoteLine)>, depth: usize) -> Result<Block> {
        let mut open: Vec<QuoteLevel> = Vec::new();
        for (level, line) in lines {
            self.depth(depth + level - 1)?;
            while open.len() > level {
                close_quote_level(&mut open);
            }
            if open.len() < level {
                if let Some(parent) = open.last_mut() {
                    parent.flush();
                }
                open.resize_with(level, QuoteLevel::default);
            }
            let Some(current) = open.last_mut() else {
                continue;
            };
            match line {
                QuoteLine::Text(inlines) => {
                    if !current.text.is_empty() && !inlines.is_empty() {
                        current.text.push(Inline::LineBreak);
                    }
                    current.text.extend(inlines);
                }
                QuoteLine::Code(block) => {
                    current.text.clear();
                    current.blocks.push(block);
                }
            }
        }
        while open.len() > 1 {
            close_quote_level(&mut open);
        }
        let mut quote = open.pop().unwrap_or_default();
        quote.flush();
        Ok(Block::BlockQuote(quote.blocks))
    }
}

enum QuoteLine {
    Text(Vec<Inline>),
    Code(Block),
}

#[derive(Default)]
struct QuoteLevel {
    blocks: Vec<Block>,
    text: Vec<Inline>,
}

impl QuoteLevel {
    fn flush(&mut self) {
        if !self.text.is_empty() {
            self.blocks
                .push(Block::Plain(std::mem::take(&mut self.text)));
        }
    }
}

fn close_quote_level(open: &mut Vec<QuoteLevel>) {
    if let Some(mut level) = open.pop()
        && let Some(parent) = open.last_mut()
    {
        level.flush();
        parent.blocks.push(Block::BlockQuote(level.blocks));
    }
}

/// Splits the start of a DokuWiki quote line into the number of `>` and the
/// offset of the text after them. A line with no text is not a quote line.
pub(crate) fn quote_marker(line: &str) -> Option<(usize, usize)> {
    let level = line.bytes().take_while(|&b| b == b'>').count();
    let text = level
        + weavon_core::shared::str_from(line, level)
            .bytes()
            .take_while(|&b| b == b' ' || b == b'\t')
            .count();
    let rest = weavon_core::shared::str_from(line, text);
    (level > 0 && !rest.is_empty() && !rest.starts_with(['\n', '\r'])).then_some((level, text))
}

pub(crate) fn append_paragraph(wiki: Wiki, blocks: &mut Vec<Block>, mut inlines: Vec<Inline>) {
    if inlines.is_empty() {
        return;
    }
    if wiki == Wiki::Media
        && let [Inline::Image(b)] = inlines.as_mut_slice()
    {
        let (_, alt, _) = &mut **b;
        let caption = std::mem::take(alt);
        blocks.push(Block::figure(
            Attr::default(),
            Caption {
                short: None,
                long: if caption.is_empty() {
                    vec![]
                } else {
                    vec![Block::Plain(caption)]
                },
            },
            vec![Block::Plain(inlines)],
        ));
    } else {
        blocks.push(Block::Para(inlines));
    }
}

fn heading(wiki: Wiki, line: &str) -> Option<(i64, &str)> {
    if wiki == Wiki::Jira {
        let [b'h', level @ b'1'..=b'6', b'.', b' ', ..] = line.as_bytes() else {
            return None;
        };
        return Some((
            i64::from(level - b'0'),
            weavon_core::shared::str_from(line, 4).trim(),
        ));
    }
    let line = line.trim_end();
    let open = line.bytes().take_while(|&c| c == b'=').count();
    if open == 0 || open > 6 || wiki == Wiki::Doku && open == 1 {
        return None;
    }
    let close = line.bytes().rev().take_while(|&c| c == b'=').count();
    if open + close >= line.len() || wiki != Wiki::Creole && open != close {
        return None;
    }
    let level = if wiki == Wiki::Doku { 7 - open } else { open };
    Some((
        level as i64,
        weavon_core::shared::str_range(line, open, line.len() - close).trim(),
    ))
}

fn is_raw_block_tag(name: &str) -> bool {
    [
        "references",
        "div",
        "center",
        "poem",
        "table",
        "tbody",
        "thead",
        "tfoot",
        "tr",
        "td",
        "th",
        "hr",
    ]
    .iter()
    .any(|tag| name.eq_ignore_ascii_case(tag))
}

pub(crate) fn is_code_block_tag(name: &str) -> bool {
    ["pre", "source", "syntaxhighlight", "haskell"]
        .iter()
        .any(|tag| name.eq_ignore_ascii_case(tag))
}

fn pipe_start(wiki: Wiki, line: &str) -> bool {
    line.starts_with('|') || wiki == Wiki::Doku && line.starts_with('^')
}
