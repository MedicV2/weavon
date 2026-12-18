use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, SortCold};

use crate::Wiki;
use crate::reader::is_code_block_tag;

pub(crate) struct PosMap<V>(Vec<(usize, V)>);

impl<V> PosMap<V> {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn push_raw(&mut self, key: usize, value: V) {
        self.0.push((key, value));
    }

    fn finish(&mut self) {
        self.0.sort_cold_by(|a, b| a.0.cmp(&b.0));
        // Keep the last value for duplicate keys, matching HashMap::insert.
        let mut write = 0;
        let len = self.0.len();
        for read in 0..len {
            if read + 1 < len && self.0[read].0 == self.0.at(read + 1).0 {
                continue;
            }
            if write != read {
                self.0.swap(write, read);
            }
            write += 1;
        }
        self.0.truncate(write);
    }

    fn insert(&mut self, key: usize, value: V) {
        if self.0.last().is_none_or(|(k, _)| *k < key) {
            self.0.push((key, value));
        } else {
            match self.0.binary_search_by_key(&key, |(k, _)| *k) {
                Ok(idx) => self.0[idx].1 = value,
                Err(idx) => self.0.insert(idx, (key, value)),
            }
        }
    }

    pub(crate) fn get(&self, key: &usize) -> Option<&V> {
        let idx = self.0.binary_search_by_key(key, |(k, _)| *k).ok()?;
        Some(&self.0[idx].1)
    }

    pub(crate) fn contains_key(&self, key: &usize) -> bool {
        self.0.binary_search_by_key(key, |(k, _)| *k).is_ok()
    }

    fn next_key(&self, at: usize) -> Option<usize> {
        self.0
            .get(self.0.partition_point(|(k, _)| *k < at))
            .map(|(k, _)| *k)
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Region {
    pub(crate) body: usize,
    pub(crate) close: usize,
    pub(crate) end: usize,
}

#[derive(Clone, Copy)]
pub(crate) struct Tag<'a> {
    pub(crate) name: &'a str,
    pub(crate) attrs: &'a str,
    pub(crate) close: bool,
    pub(crate) single: bool,
    pub(crate) end: usize,
}

pub(crate) struct Scan<'a> {
    pub(crate) text: &'a str,
    pub(crate) tags: PosMap<Tag<'a>>,
    pub(crate) tables: PosMap<usize>,
    pub(crate) ref_definition_lines: PosMap<(usize, usize)>,
    regions: PosMap<Region>,
    /// Opening code block and blockquote tags, which end the text of a table cell.
    cell_breaks: Vec<usize>,
    /// Region starts that repeated calls of `skip` reach from the start of the text.
    top_regions: Vec<usize>,
    /// Starts of the empty lines, where the marks of a DokuWiki quote stop.
    empty_lines: Vec<usize>,
}

struct PairScan<'a> {
    wiki: Wiki,
    braces: Vec<(usize, usize)>,
    brackets: Vec<(usize, usize, Option<usize>)>,
    last_blank: Option<usize>,
    notes: Vec<usize>,
    references: Vec<(usize, Tag<'a>)>,
    tags: Vec<(String, Vec<(usize, usize)>)>,
    macros: [Vec<(usize, usize)>; 3],
    last_comment_end: Option<usize>,
    last_creole_code_end: Option<usize>,
    last_creole_plugin_end: Option<usize>,
    last_literal_end: Vec<(String, usize)>,
    last_code: Option<usize>,
    last_noformat: Option<usize>,
    literal: Option<(&'a str, usize, usize)>,
}

impl PairScan<'_> {
    fn newline(&mut self, at: usize, tail: &str) {
        if let Some(after_line) = tail.strip_prefix('\n') {
            if self.wiki == Wiki::Media {
                if after_line
                    .trim_start_matches([' ', '\t', '\r'])
                    .starts_with('\n')
                {
                    self.last_blank = Some(at);
                }
            } else {
                while self
                    .brackets
                    .last()
                    .is_some_and(|&(_, width, _)| width == 1)
                {
                    self.brackets.pop();
                }
            }
        }
    }
}

impl<'a> Scan<'a> {
    pub(crate) fn new(text: &'a str, wiki: Wiki) -> Self {
        let mut scan = Self {
            text,
            tags: PosMap::new(),
            tables: PosMap::new(),
            ref_definition_lines: PosMap::new(),
            regions: PosMap::new(),
            cell_breaks: Vec::new(),
            top_regions: Vec::new(),
            empty_lines: Vec::new(),
        };
        scan.pairs(wiki);
        if wiki == Wiki::Doku {
            scan.empty_lines = text
                .bytes()
                .enumerate()
                .filter(|&(at, byte)| {
                    byte == b'\n' && (at == 0 || text.as_bytes().get(at - 1) == Some(&b'\n'))
                })
                .map(|(at, _)| at)
                .collect();
        }
        if wiki == Wiki::Media {
            scan.table_pairs();
            scan.cell_breaks = scan
                .tags
                .0
                .iter()
                .filter(|(_, tag)| {
                    !tag.close
                        && (is_code_block_tag(tag.name)
                            || tag.name.eq_ignore_ascii_case("blockquote"))
                })
                .map(|(at, _)| *at)
                .collect();
            let mut at = 0;
            while let Some(start) = scan.regions.next_key(at)
                && let Some(region) = scan.regions.get(&start)
            {
                scan.top_regions.push(start);
                at = region.end;
            }
        }
        scan
    }

    pub(crate) fn region(&self, at: usize, end: usize) -> Option<Region> {
        self.regions.get(&at).copied().filter(|r| r.end <= end)
    }

    /// Returns the start of the first empty line at or after the line start
    /// `at`, or `end`. A line of spaces does not stop a mark in Pandoc, so it
    /// does not count.
    pub(crate) fn empty_line(&self, at: usize, end: usize) -> usize {
        self.empty_lines
            .get(self.empty_lines.partition_point(|&line| line < at))
            .map_or(end, |&line| line.min(end))
    }

    /// Returns the first opening code block or blockquote tag at or after `at`.
    pub(crate) fn next_cell_break(&self, at: usize) -> Option<usize> {
        self.cell_breaks
            .get(self.cell_breaks.partition_point(|&tag| tag < at))
            .copied()
    }

    /// Walks from `at` the way repeated calls of `skip` do, until no region
    /// starts before `stop`, and returns the position that the walk reached.
    /// The walk enters a link that holds `stop`, because a block tag ends a link.
    pub(crate) fn skip_regions(&self, mut at: usize, stop: usize, end: usize) -> usize {
        while let Some(region) = self.regions.next_key(at).filter(|&region| region < stop) {
            // A walk that reaches a top region also reaches each next top region
            // before `stop`, because each top region ends before the next starts.
            let last = self
                .top_regions
                .binary_search(&region)
                .map_or(region, |first| {
                    self.top_regions[first..]
                        .partition_point(|&top| top < stop)
                        .checked_sub(1)
                        .map_or(region, |run| self.top_regions.copy_at(first + run))
                });
            at = if self.text.as_bytes().get(last) == Some(&b'[')
                && self
                    .region(last, end)
                    .is_some_and(|region| region.end > stop)
            {
                last + 1
            } else {
                self.skip(last, end)
            };
        }
        at
    }

    pub(crate) fn skip(&self, at: usize, end: usize) -> usize {
        self.region(at, end).map_or_else(
            || at + char_len(weavon_core::shared::str_from(self.text, at)),
            |r| r.end,
        )
    }

    pub(crate) fn split(&self, start: usize, end: usize, separator: &str) -> Vec<(usize, usize)> {
        let mut fields = Vec::new();
        let mut first = start;
        let mut at = start;
        while at < end {
            if let Some(region) = self.region(at, end) {
                at = region.end;
            } else if weavon_core::shared::str_range(self.text, at, end).starts_with(separator) {
                fields.push((first, at));
                at += separator.len();
                first = at;
            } else {
                at += char_len(weavon_core::shared::str_range(self.text, at, end));
            }
        }
        fields.push((first, end));
        fields
    }

    fn pair(&mut self, at: usize, body: usize, close: usize, end: usize) {
        self.regions.push_raw(at, Region { body, close, end });
    }

    fn pairs(&mut self, wiki: Wiki) {
        let text = self.text;
        let mut at = 0;
        let mut scan = PairScan {
            wiki,
            braces: Vec::new(),
            brackets: Vec::new(),
            last_blank: None,
            notes: Vec::new(),
            references: Vec::new(),
            tags: Vec::new(),
            macros: [Vec::new(), Vec::new(), Vec::new()],
            last_comment_end: text.rfind("-->"),
            last_creole_code_end: text.rfind("}}}"),
            last_creole_plugin_end: (wiki == Wiki::Creole).then(|| text.rfind(">>>")).flatten(),
            last_literal_end: if matches!(wiki, Wiki::Media | Wiki::Doku) {
                last_literal_ends(text)
            } else {
                Vec::new()
            },
            last_code: (wiki == Wiki::Jira).then(|| text.rfind("{code}")).flatten(),
            last_noformat: (wiki == Wiki::Jira)
                .then(|| text.rfind("{noformat}"))
                .flatten(),
            literal: None,
        };
        while at < text.len() {
            let tail = weavon_core::shared::str_from(text, at);
            let advance = if let Some(literal) = scan.literal {
                self.literal_step(&mut scan, literal, at, tail)
            } else if wiki == Wiki::Creole && tail.starts_with('~') && tail.len() > 1 {
                1 + char_len(weavon_core::shared::str_from(tail, 1))
            } else if wiki == Wiki::Creole
                && let Some(body) = tail.strip_prefix("<<<")
                && scan
                    .last_creole_plugin_end
                    .is_some_and(|close| close >= at + 3)
                && let Some(close) = body.find(">>>")
            {
                self.pair(at, at + 3, at + 3 + close, at + 6 + close);
                close + 6
            } else if wiki == Wiki::Jira
                && tail.starts_with('\\')
                && weavon_core::shared::str_from(tail, 1).starts_with(['[', ']'])
            {
                2
            } else if matches!(wiki, Wiki::Media | Wiki::Doku)
                && tail.starts_with("<!--")
                && scan.last_comment_end.is_some_and(|end| end >= at + 4)
            {
                self.comment(&mut scan, at, tail)
            } else if matches!(wiki, Wiki::Media | Wiki::Doku)
                && tail.starts_with('<')
                && let Some(tag) = tag_at(text, at)
            {
                self.tag_step(&mut scan, at, tag)
            } else if let Some(after_brace) = tail.strip_prefix('{') {
                self.brace_step(&mut scan, at, tail, after_brace)
            } else if tail.starts_with("}}") {
                let run = tail.bytes().take_while(|&b| b == b'}').count();
                self.close_braces(&mut scan.braces, at, run);
                run
            } else if tail.starts_with('[') {
                let run = tail.bytes().take_while(|&b| b == b'[').count();
                let mut offset = 0;
                while offset < run {
                    let width = if wiki != Wiki::Jira && run - offset >= 2 {
                        2
                    } else {
                        1
                    };
                    scan.brackets.push((at + offset, width, None));
                    offset += width;
                }
                run
            } else if tail.starts_with(']') {
                self.close_brackets(&mut scan, at, tail)
            } else if wiki == Wiki::Media && tail.starts_with('|') {
                if let Some((start, 2, label)) = scan.brackets.last_mut()
                    && scan.braces.last().is_none_or(|&(brace, _)| brace < *start)
                {
                    label.get_or_insert(at);
                }
                1
            } else if wiki == Wiki::Doku && tail.starts_with("((") {
                scan.notes.push(at);
                2
            } else if wiki == Wiki::Doku && tail.starts_with("))") {
                if let Some(start) = scan.notes.pop() {
                    self.pair(start, start + 2, at, at + 2);
                }
                2
            } else {
                char_len(tail)
            };
            scan.newline(at, tail);
            at += advance;
        }
        self.regions.finish();
        self.reference_pairs(scan.references);
        self.regions.finish();
        self.ref_definition_lines.finish();
    }

    fn literal_step(
        &mut self,
        scan: &mut PairScan<'a>,
        (name, start, body): (&'a str, usize, usize),
        at: usize,
        tail: &str,
    ) -> usize {
        if tail.starts_with("</")
            && let Some(tag) = tag_at(self.text, at)
            && tag.name.eq_ignore_ascii_case(name)
        {
            self.tags.insert(at, tag);
            self.pair(start, body, at, tag.end);
            scan.literal = None;
            tag.end - at
        } else {
            char_len(tail)
        }
    }

    fn comment(&mut self, scan: &mut PairScan<'a>, at: usize, tail: &str) -> usize {
        let text = self.text;
        let wiki = scan.wiki;
        let close = at
            + 4
            + weavon_core::shared::str_from(tail, 4)
                .find("-->")
                .unwrap_or_default();
        self.pair(at, at + 4, close, close + 3);
        if wiki == Wiki::Media && !scan.braces.is_empty() {
            let mut cursor = at + 4;
            while !scan.braces.is_empty()
                && let Some(offset) =
                    weavon_core::shared::str_range(text, cursor, close).find(['{', '}'])
            {
                cursor += offset;
                let mark = text.as_bytes().get(cursor).copied().unwrap_or(0);
                let run = weavon_core::shared::str_range(text, cursor, close)
                    .bytes()
                    .take_while(|&b| b == mark)
                    .count();
                if mark == b'{' {
                    self.open_braces(&mut scan.braces, cursor, run, wiki);
                } else {
                    self.close_braces(&mut scan.braces, cursor, run);
                }
                cursor += run;
            }
        }
        close + 3 - at
    }

    fn tag_step(&mut self, scan: &mut PairScan<'a>, at: usize, tag: Tag<'a>) -> usize {
        let wiki = scan.wiki;
        let name = tag.name.to_ascii_lowercase();
        self.tags.insert(at, tag);
        if wiki == Wiki::Media && name == "ref" {
            if tag.close || !(tag.single || tag.attrs.contains('/')) {
                scan.references.push((at, tag));
            }
        } else if tag.close {
            if let Some((start, body)) = scan
                .tags
                .iter_mut()
                .find(|(k, _)| *k == name)
                .and_then(|(_, v)| v.pop())
            {
                self.pair(start, body, at, tag.end);
            }
        } else if !tag.single {
            if is_literal_tag(&name, wiki) {
                if scan
                    .last_literal_end
                    .iter()
                    .find(|(k, _)| *k == name)
                    .is_some_and(|&(_, end)| end >= tag.end)
                {
                    scan.literal = Some((tag.name, at, tag.end));
                }
            } else if weavon_data::cold::contains_line(
                weavon_data::cold::WIKI_SCAN_TAGS,
                name.as_str(),
            ) {
                if let Some((_, stack)) = scan.tags.iter_mut().find(|(k, _)| *k == name) {
                    stack.push((at, tag.end));
                } else {
                    scan.tags.push((name, vec![(at, tag.end)]));
                }
            }
        }
        tag.end - at
    }

    fn brace_step(
        &mut self,
        scan: &mut PairScan<'a>,
        at: usize,
        tail: &str,
        after_brace: &str,
    ) -> usize {
        let text = self.text;
        let wiki = scan.wiki;
        let run = tail.bytes().take_while(|&b| b == b'{').count();
        if wiki == Wiki::Creole
            && run == 3
            && scan.last_creole_code_end.is_some_and(|end| end >= at + 3)
        {
            if let Some(close) = weavon_core::shared::str_from(tail, 3).find("}}}") {
                self.pair(at, at + 3, at + 3 + close, at + 6 + close);
                return 6 + close;
            }
        } else if run >= 2 {
            self.open_braces(&mut scan.braces, at, run, wiki);
        } else if wiki == Wiki::Jira
            && let Some(end) = after_brace.find(['}', '\n', '{'])
            && tail.as_bytes().get(end + 1) == Some(&b'}')
        {
            let end = at + end + 2;
            let spec = weavon_core::shared::str_range(text, at + 1, end - 1);
            let (name, args) = spec.split_once(':').unwrap_or((spec, ""));
            let closing = match name {
                "code" => scan.last_code.map(|at| ("{code}", at)),
                "noformat" => scan.last_noformat.map(|at| ("{noformat}", at)),
                _ => None,
            };
            if let Some((mark, last)) = closing
                && last >= end
                && let Some(offset) = weavon_core::shared::str_from(text, end).find(mark)
            {
                let close = end + offset;
                let after = close + mark.len();
                self.pair(at, end, close, after);
                return after - at;
            }
            let macro_slot = weavon_ast::match_name! { name,
                "quote" => Some(0),
                "panel" => Some(1),
                "color" => Some(2),
                _ => None,
            };
            if let Some(slot) = macro_slot {
                let stack = &mut scan.macros[slot];
                if args.is_empty()
                    && let Some((start, body)) = stack.pop()
                {
                    self.pair(start, body, at, end);
                } else {
                    stack.push((at, end));
                }
            }
            return end - at;
        }
        run
    }

    fn close_brackets(&mut self, scan: &mut PairScan<'a>, at: usize, tail: &str) -> usize {
        let run = tail.bytes().take_while(|&b| b == b']').count();
        let mut offset = 0;
        while offset < run
            && let Some(&(start, width, label)) = scan.brackets.last()
        {
            if scan.last_blank.is_some_and(|blank| {
                (width == 1 && start < blank) || label.is_some_and(|pipe| pipe < blank)
            }) {
                scan.brackets.pop();
                continue;
            }
            if run - offset < width {
                break;
            }
            scan.brackets.pop();
            self.pair(start, start + width, at + offset, at + offset + width);
            offset += width;
        }
        run
    }

    fn reference_pairs(&mut self, references: Vec<(usize, Tag<'_>)>) {
        let mut closes = Vec::new();
        let mut definition_line = 0..0;
        for (at, tag) in references.into_iter().rev() {
            if tag.close {
                closes.push((at, tag.end));
                continue;
            }
            let Some(&(first_close, _)) = closes.last() else {
                continue;
            };
            let definition = self.ref_definition_start(tag.end, first_close);
            if let Some(start) = definition
                && !definition_line.contains(&start)
            {
                let line_start = weavon_core::shared::str_to(self.text, start)
                    .rfind('\n')
                    .map_or(0, |at| at + 1);
                let line_end = line_end(self.text, start);
                definition_line = line_start..line_end;
            }
            if definition.is_some() && first_close < definition_line.end {
                let next_line = definition_line.end.saturating_add(1).min(self.text.len());
                // A definition on the closing tag's line consumes the remaining
                // tokens of that line. Pair the note with a later closing tag.
                if closes.first().is_none_or(|&(close, _)| close < next_line) {
                    continue;
                }
                while closes.last().is_some_and(|&(close, _)| close < next_line) {
                    closes.pop();
                }
                self.ref_definition_lines
                    .push_raw(tag.end, (first_close, next_line));
            }
            if let Some((close, end)) = closes.pop() {
                self.pair(at, tag.end, close, end);
            }
        }
    }

    fn ref_definition_start(&self, body: usize, close: usize) -> Option<usize> {
        let mut at = body;
        while weavon_core::shared::str_range(self.text, at, close).starts_with("{{")
            && let Some(template) = self.region(at, close)
        {
            at = template.end;
        }
        weavon_core::shared::str_range(self.text, at, close)
            .starts_with(':')
            .then_some(at)
    }

    fn open_braces(&self, braces: &mut Vec<(usize, usize)>, at: usize, run: usize, wiki: Wiki) {
        let mut offset = 0;
        while run - offset >= 2 {
            let width = if wiki == Wiki::Media && run - offset == 3 {
                3
            } else {
                2
            };
            let name_start = at + offset + width;
            if wiki != Wiki::Media
                || width == 3
                || weavon_core::shared::str_from(self.text, name_start)
                    .starts_with(|ch: char| ch.is_alphanumeric() || matches!(ch, '_' | ':' | '#'))
            {
                braces.push((at + offset, width));
            }
            offset += width;
        }
    }

    fn close_braces(&mut self, braces: &mut Vec<(usize, usize)>, at: usize, run: usize) {
        let mut offset = 0;
        while let Some(&(start, width)) = braces.last() {
            if run - offset < width {
                break;
            }
            braces.pop();
            self.pair(start, start + width, at + offset, at + offset + width);
            offset += width;
        }
    }

    fn table_pairs(&mut self) {
        let mut opens = Vec::new();
        let mut line = 0;
        while line < self.text.len() {
            let next = line_end(self.text, line);
            let trimmed = weavon_core::shared::str_range(self.text, line, next)
                .trim_start_matches([' ', '\t']);
            let at = next - trimmed.len();
            if trimmed.starts_with("{|") {
                opens.push(at);
            } else if trimmed.starts_with("|}")
                && let Some(open) = opens.pop()
            {
                self.tables.push_raw(open, at);
            }
            let mut at = line;
            let mut end = next;
            while at < end {
                let after = if !opens.is_empty() {
                    self.table_skip(at, self.text.len())
                } else if let Some(tag) = self.tags.get(&at)
                    && weavon_ast::is_name!(
                        tag.name.to_ascii_lowercase().as_str(),
                        "div" | "references" | "blockquote" | "ul" | "ol" | "li"
                    )
                {
                    tag.end
                } else {
                    self.skip(at, self.text.len())
                };
                if after > end {
                    end = line_end(self.text, after);
                }
                at = after;
            }
            line = end.saturating_add(1);
        }
        self.tables.finish();
    }

    pub(crate) fn table_skip(&self, at: usize, end: usize) -> usize {
        // A template can contain table markers in its arguments.
        if weavon_core::shared::str_from(self.text, at).starts_with("{{") {
            self.skip(at, end)
        } else {
            at + char_len(weavon_core::shared::str_from(self.text, at))
        }
    }
}

fn is_literal_tag(name: &str, wiki: Wiki) -> bool {
    weavon_ast::is_name!(
        name,
        "nowiki" | "source" | "syntaxhighlight" | "pre" | "haskell" | "file" | "html" | "latex"
    ) || wiki == Wiki::Doku && matches!(name, "code" | "php")
}

fn last_literal_ends(text: &str) -> Vec<(String, usize)> {
    let mut ends: Vec<(String, usize)> = Vec::new();
    for (at, _) in text.match_indices("</") {
        if let Some(tag) = tag_at(text, at) {
            let name = tag.name.to_ascii_lowercase();
            if is_literal_tag(&name, Wiki::Doku) {
                if let Some(entry) = ends.iter_mut().find(|(k, _)| *k == name) {
                    entry.1 = at;
                } else {
                    ends.push((name, at));
                }
            }
        }
    }
    ends
}

pub(crate) fn tag_at(text: &str, at: usize) -> Option<Tag<'_>> {
    let tail = weavon_core::shared::str_from(text, at + 1);
    let close = tail.starts_with('/');
    let body = if close {
        weavon_core::shared::str_from(tail, 1)
    } else {
        tail
    };
    let name_end = body.bytes().take_while(u8::is_ascii_alphanumeric).count();
    if name_end == 0
        || !body
            .as_bytes()
            .first()
            .copied()
            .unwrap_or(0)
            .is_ascii_alphabetic()
    {
        return None;
    }
    let rest = body.get(name_end..).unwrap_or_default();
    if !rest.starts_with(|c: char| c.is_ascii_whitespace() || matches!(c, '>' | '/')) {
        return None;
    }
    let mut quote = None;
    for (index, ch) in rest.char_indices() {
        if ch == '<' {
            break;
        }
        if quote == Some(ch) {
            quote = None;
        } else if quote.is_none() {
            if matches!(ch, '\'' | '"') {
                quote = Some(ch);
            } else if ch == '>' {
                let attrs = weavon_core::shared::str_to(rest, index).trim();
                let end = at + 2 + usize::from(close) + name_end + index;
                return Some(Tag {
                    name: body.get(..name_end).unwrap_or_default(),
                    attrs: attrs.strip_suffix('/').unwrap_or(attrs),
                    close,
                    single: attrs.ends_with('/'),
                    end,
                });
            }
        }
    }
    None
}

pub(crate) fn attrs(mut text: &str) -> Attr {
    let mut attr = Attr::default();
    while !text.is_empty() {
        text = text.trim_start();
        let end = text
            .find(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or(text.len());
        let key = weavon_core::shared::str_to(text, end);
        text = weavon_core::shared::str_from(text, end).trim_start();
        let mut value = "";
        if let Some(after) = text.strip_prefix('=') {
            text = after.trim_start();
            if text.starts_with(['"', '\'']) {
                let delimiter = text.as_bytes().first().copied().unwrap_or(0) as char;
                text = weavon_core::shared::str_from(text, 1);
                let end = text.find(delimiter).unwrap_or(text.len());
                value = weavon_core::shared::str_to(text, end);
                text = text.get(end + 1..).unwrap_or("");
            } else {
                let end = text.find(char::is_whitespace).unwrap_or(text.len());
                value = weavon_core::shared::str_to(text, end);
                text = weavon_core::shared::str_from(text, end);
            }
        }
        if key.is_empty() {
            continue;
        }
        match key.to_ascii_lowercase().as_str() {
            "id" => attr.id = weavon_core::shared::text_from(value),
            "class" => {
                attr.classes = value
                    .split_whitespace()
                    .map(weavon_ast::Text::new)
                    .collect()
            }
            _ => attr.attributes.push((
                key.to_ascii_lowercase().into(),
                weavon_core::shared::text_from(value),
            )),
        }
    }
    attr
}

pub(crate) fn char_len(text: &str) -> usize {
    text.chars().next().map_or(0, char::len_utf8)
}

pub(crate) fn line_end(text: &str, start: usize) -> usize {
    start
        + weavon_core::shared::str_from(text, start)
            .find('\n')
            .unwrap_or(text.len() - start)
}
