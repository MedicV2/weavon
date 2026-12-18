mod delimiters;
mod links;

use crate::CrateResult as Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Block, Format, Inline, MathType, QuoteType, Target, Text};
use weavon_core::Extension;
use weavon_core::shared::{named_entity, numeric_entity, stringify};

use crate::Wiki;
use crate::reader::Parser;
use crate::scan::{Region, Scan, attrs, char_len};
use delimiters::Delimiters;
use links::{angle_email, creole_image, creole_link};

type Parsed = Option<(usize, Option<Inline>)>;

impl Parser<'_> {
    pub(crate) fn inlines(
        &mut self,
        scan: &Scan<'_>,
        start: usize,
        end: usize,
        depth: usize,
    ) -> Result<Vec<Inline>> {
        let delimiters = self.delimiters(scan, start, end);
        self.inline_range(scan, start, end, depth, &delimiters)
    }

    pub(crate) fn preformatted_line(
        &mut self,
        scan: &Scan<'_>,
        start: usize,
        end: usize,
        depth: usize,
    ) -> Result<Vec<Inline>> {
        let mut delimiters = Delimiters::default();
        delimiters.media_apostrophes(scan, start, end);
        let mut result = Vec::new();
        let mut plain_start = start;
        let mut at = start;
        while at < end
            && let Some(tail) = scan.text.get(at..end)
        {
            let delimiter = delimiters
                .get_pair(at)
                .map(|(mark, close)| close + mark.len());
            let region = scan.region(at, end);
            if let Some(next) = delimiter.or(region.map(|region| region.end)) {
                if let Some(plain) = scan.text.get(plain_start..at) {
                    append_code(&mut result, plain);
                }
                if let Some(region) = region
                    && scan
                        .tags
                        .get(&at)
                        .is_some_and(|tag| tag.name.eq_ignore_ascii_case("nowiki"))
                    && let Some(body) = scan.text.get(region.body..region.close)
                {
                    for (index, line) in body.split('\n').enumerate() {
                        if index > 0 {
                            result.push(Inline::LineBreak);
                        }
                        result.push(Inline::code(Attr::default(), preformatted_text(line)));
                    }
                } else {
                    let items = self.inline_range(scan, at, next, depth, &delimiters)?;
                    result.extend(code_runs(items, &Attr::default()));
                }
                at = next;
                plain_start = next;
            } else {
                at += char_len(tail);
            }
        }
        if let Some(plain) = scan.text.get(plain_start..end) {
            append_code(&mut result, plain);
        }
        Ok(result)
    }

    fn inline_range(
        &mut self,
        scan: &Scan<'_>,
        start: usize,
        end: usize,
        depth: usize,
        delimiters: &Delimiters,
    ) -> Result<Vec<Inline>> {
        Ok(self
            .inline_run(scan, start, end, depth, delimiters, None)?
            .0)
    }

    fn inline_run(
        &mut self,
        scan: &Scan<'_>,
        start: usize,
        end: usize,
        depth: usize,
        delimiters: &Delimiters,
        line: Option<usize>,
    ) -> Result<(Vec<Inline>, usize)> {
        self.depth(depth)?;
        let mut result = InlineBuffer::default();
        let mut at = start;
        while at < end
            && let Some(tail) = scan.text.get(at..end)
        {
            if line.is_some()
                && scan
                    .tags
                    .get(&at)
                    .is_some_and(|tag| !tag.close && matches!(tag.name, "code" | "file"))
                && scan.region(at, scan.text.len()).is_some()
            {
                break;
            }
            if self.wiki == Wiki::Media
                && tail.starts_with('<')
                && let Some(tag) = scan.tags.get(&at).filter(|tag| {
                    tag.name.eq_ignore_ascii_case("code") || tag.name.eq_ignore_ascii_case("tt")
                })
                && let Some(region) = scan.region(at, end)
                && let Some(items) = self.marked_code(scan, region, attrs(tag.attrs), depth + 1)?
            {
                for item in items {
                    result.push(item);
                }
                at = region.end;
                continue;
            }
            let reach = match line {
                Some(blank) if tail.starts_with("((") => blank,
                _ => end,
            };
            let parsed = if let Some(parsed) = self.recursive_inline(scan, at, reach, depth + 1)? {
                Some(parsed)
            } else {
                self.special(scan, at, end)?
            };
            if let Some((next, item)) = parsed {
                if let Some(Inline::Str(text)) = item.as_ref()
                    && scan
                        .tags
                        .get(&at)
                        .is_some_and(|tag| tag.name.eq_ignore_ascii_case("nowiki"))
                {
                    result.literal_words(text);
                } else if matches!(item, Some(Inline::Space)) {
                    result.space(Inline::Space);
                } else if let Some(item) = item {
                    if matches!(item, Inline::LineBreak) {
                        result.trim();
                    }
                    result.push(item);
                }
                at = next;
                if matches!(result.items.last(), Some(Inline::LineBreak)) {
                    if self.wiki == Wiki::Jira
                        && weavon_core::shared::str_range(scan.text, at, end)
                            .trim_start_matches([' ', '\t', '\r'])
                            .starts_with('\n')
                    {
                        result.push(Inline::LineBreak);
                    }
                    let rest = weavon_core::shared::str_range(scan.text, at, end);
                    at += if line.is_some() && !rest.starts_with('\n') {
                        rest.bytes()
                            .take_while(|&b| matches!(b, b' ' | b'\t'))
                            .count()
                    } else {
                        rest.bytes().take_while(u8::is_ascii_whitespace).count()
                    };
                }
            } else if let Some((mark, close)) = delimiters.get_pair(at)
                && close <= end
            {
                let body = at + mark.len();
                let close_end = if close == end
                    || !weavon_core::shared::str_range(scan.text, close, end).starts_with(mark)
                {
                    close
                } else {
                    close + mark.len()
                };
                let item = if mark == "%%" {
                    result.literal_words(weavon_core::shared::str_range(scan.text, body, close));
                    at = close_end;
                    continue;
                } else if mark == "??" {
                    result.push(Inline::Str(weavon_core::shared::text_from("—")));
                    result.space(Inline::Space);
                    Inline::Emph(self.inline_range(scan, body, close, depth + 1, delimiters)?)
                } else if mark.starts_with('$') {
                    Inline::Math(
                        if mark == "$$" {
                            MathType::DisplayMath
                        } else {
                            MathType::InlineMath
                        },
                        weavon_core::shared::text_from(weavon_core::shared::str_range(
                            scan.text, body, close,
                        )),
                    )
                } else {
                    let mut content =
                        self.inline_range(scan, body, close, depth + 1, delimiters)?;
                    if self.wiki == Wiki::Creole {
                        let text = weavon_core::shared::str_range(scan.text, body, close);
                        if text.starts_with(char::is_whitespace) {
                            content.insert(0, Inline::Space);
                        }
                        if text.ends_with(char::is_whitespace)
                            && !matches!(content.last(), Some(Inline::Space))
                        {
                            content.push(Inline::Space);
                        }
                    }
                    if self.wiki == Wiki::Doku && mark == "''" {
                        Inline::code(Attr::default(), stringify(&content))
                    } else {
                        wrap(mark, content)
                    }
                };
                result.push(item);
                at = close_end;
            } else {
                if line.is_some() && tail.starts_with('\n') {
                    break;
                }
                let Some(next) = self.text_step(scan, &mut result, start, at, tail) else {
                    break;
                };
                at = next;
            }
        }
        result.trim();
        Ok((result.items, at))
    }

    fn text_step(
        &self,
        scan: &Scan<'_>,
        result: &mut InlineBuffer,
        start: usize,
        mut at: usize,
        tail: &str,
    ) -> Option<usize> {
        let after_escape = tail.strip_prefix('\\');
        let starts_word = || {
            at == start
                || scan
                    .text
                    .get(..at)
                    .is_none_or(|prefix| !prefix.ends_with(char::is_alphanumeric))
        };
        if self.wiki == Wiki::Creole
            && let Some(escaped) = tail.strip_prefix('~')
            && !escaped.is_empty()
            && !escaped.starts_with(char::is_whitespace)
        {
            let len = if url_start(escaped) {
                url_end(escaped)
            } else {
                char_len(escaped)
            };
            result
                .word
                .push_str(weavon_core::shared::str_to(escaped, len));
            at += 1 + len;
        } else if self.wiki == Wiki::Jira
            && starts_word()
            && let Some((len, glyph)) = jira_emoticon(tail)
        {
            result.word.push(glyph);
            at += len;
        } else if self.wiki == Wiki::Jira
            && let Some(escaped) = after_escape
            && let Some((len, _)) = jira_emoticon(escaped)
            && let Some(emoticon) = escaped.get(..len)
        {
            result.word.push_str(emoticon);
            at += len + 1;
        } else if self.wiki == Wiki::Jira
            && let Some(ch) = after_escape.and_then(|escaped| escaped.chars().next())
            && "[]_*{}!+^~-".contains(ch)
        {
            result.word.push(ch);
            at += 2;
        } else if tail.starts_with('&')
            && self.wiki != Wiki::Creole
            && let Some((len, value)) = entity(tail)
        {
            result.word.push_str(&value);
            at += len;
        } else if wiki_url_start(self.wiki, tail) && starts_word() {
            let len = url_end_with_pipe(tail, self.wiki == Wiki::Media);
            let url = weavon_core::shared::str_to(tail, len);
            let target = url.replace('|', "%7C");
            result.push(link(
                Attr::default(),
                vec![Inline::Str(weavon_core::shared::text_from(url))],
                &target,
                "",
            ));
            at += len;
        } else if self.enabled(Extension::Smart) && tail.starts_with("...") {
            result.word.push('…');
            at += 3;
        } else if (self.enabled(Extension::Smart) || self.wiki == Wiki::Jira)
            && tail.starts_with("--")
        {
            let em = tail.starts_with("---");
            result.word.push(if em { '—' } else { '–' });
            at += if em { 3 } else { 2 };
        } else {
            let ch = tail.chars().next()?;
            match ch {
                '\n' if self.wiki == Wiki::Jira => result.space(Inline::LineBreak),
                '\n' if self.wiki != Wiki::Creole => {
                    let east_asian = self.enabled(Extension::EastAsianLineBreaks)
                        && scan
                            .text
                            .get(..at)
                            .and_then(|prefix| prefix.chars().next_back())
                            .is_some_and(wide)
                        && tail.chars().nth(1).is_some_and(wide);
                    if !east_asian {
                        result.space(Inline::SoftBreak);
                    }
                }
                ' ' | '\t' | '\r' | '\n' => result.space(Inline::Space),
                '\'' if self.enabled(Extension::Smart)
                    && tail.as_bytes().get(1) != Some(&b'\'') =>
                {
                    result.word.push('’')
                }
                _ => result.word.push(ch),
            }
            at += ch.len_utf8();
        }
        Some(at)
    }

    fn recursive_inline(
        &mut self,
        scan: &Scan<'_>,
        at: usize,
        end: usize,
        depth: usize,
    ) -> Result<Parsed> {
        let Some(region) = scan.region(at, end) else {
            return Ok(None);
        };
        let tail = weavon_core::shared::str_range(scan.text, at, end);
        if matches!(self.wiki, Wiki::Media | Wiki::Doku)
            && let Some(tag) = scan.tags.get(&at)
        {
            if self.wiki == Wiki::Media && tag.name.eq_ignore_ascii_case("ref") {
                return self.reference(scan, region, depth);
            }
            if let Some(name) = container_tag(tag.name)
                && !(self.wiki == Wiki::Media && matches!(name, "s" | "u"))
            {
                return self.tag_container(scan, region, name, depth);
            }
        }
        if tail.starts_with("[[") {
            match self.wiki {
                Wiki::Doku => return self.doku_link(scan, region, depth),
                Wiki::Creole => return Ok(creole_link(scan, region)),
                Wiki::Media => return self.media_link(scan, region, end, depth),
                Wiki::Jira => {}
            }
        }
        if tail.starts_with('[') && matches!(self.wiki, Wiki::Jira | Wiki::Media) {
            return self.external_link(scan, region, depth);
        }
        if self.wiki == Wiki::Doku && tail.starts_with("{{") {
            return self
                .doku_image(scan, region, depth)
                .map(|node| Some((region.end, Some(node))));
        }
        if self.wiki == Wiki::Doku && tail.starts_with("((") {
            let content = self.inlines(scan, region.body, region.close, depth)?;
            return Ok(Some((
                region.end,
                Some(Inline::Note(vec![Block::Para(content)])),
            )));
        }
        if self.wiki == Wiki::Jira && tail.starts_with("{color:") {
            return self.jira_color(scan, at, region, depth);
        }
        Ok(None)
    }

    fn jira_color(
        &mut self,
        scan: &Scan<'_>,
        at: usize,
        region: Region,
        depth: usize,
    ) -> Result<Parsed> {
        let color = weavon_core::shared::str_range(scan.text, at + 7, region.body - 1);
        let content = self.inlines(scan, region.body, region.close, depth)?;
        let node = Inline::span(
            Attr::new(
                "",
                vec![],
                vec![(
                    weavon_core::shared::text_from("color"),
                    weavon_core::shared::text_from(color),
                )],
            ),
            content,
        );
        Ok(Some((region.end, Some(node))))
    }

    fn tag_container(
        &mut self,
        scan: &Scan<'_>,
        region: Region,
        name: &'static str,
        depth: usize,
    ) -> Result<Parsed> {
        let content = self.inlines(scan, region.body, region.close, depth)?;
        let node = weavon_ast::match_name! { name,
            "sup" => Inline::Superscript(content),
            "sub" => Inline::Subscript(content),
            "u" => Inline::Underline(content),
            "mark" | "kbd" => Inline::span(
                Attr::new("", vec![weavon_core::shared::text_from(name)], vec![]),
                content,
            ),
            _ => Inline::Strikeout(content),
        };
        Ok(Some((region.end, Some(node))))
    }

    fn special(&mut self, scan: &Scan<'_>, at: usize, end: usize) -> Result<Parsed> {
        let tail = weavon_core::shared::str_range(scan.text, at, end);
        let region = scan.region(at, end);
        if tail.starts_with("\\\\")
            && self.wiki != Wiki::Media
            && (self.wiki != Wiki::Jira
                || !weavon_core::shared::str_from(tail, 2).trim().is_empty())
            && (self.wiki != Wiki::Doku
                || weavon_core::shared::str_from(tail, 2).starts_with(char::is_whitespace)
                || tail.len() == 2)
        {
            return Ok(Some((at + 2, Some(Inline::LineBreak))));
        }
        if self.wiki == Wiki::Media
            && tail.starts_with("__")
            && let Some(mark) = behavior_switch(tail)
        {
            self.notoc |= mark == "__NOTOC__";
            return Ok(Some((at + mark.len(), None)));
        }
        if self.wiki == Wiki::Doku
            && let Some(address) = angle_email(tail)
        {
            return Ok(Some((
                at + address.len() + 2,
                Some(link(
                    Attr::default(),
                    vec![Inline::Str(weavon_core::shared::text_from(address))],
                    &weavon_data::concat2("mailto:", address),
                    "",
                )),
            )));
        }
        if self.wiki == Wiki::Creole
            && tail.starts_with("<<<")
            && let Some(r) = region
        {
            return Ok(Some((r.end, None)));
        }
        if matches!(self.wiki, Wiki::Media | Wiki::Doku) {
            if tail.starts_with("<!--")
                && let Some(region) = region
            {
                return Ok(Some((region.end, Some(Inline::Space))));
            }
            if tail.starts_with('<')
                && let Some(tag) = scan.tags.get(&at).copied().or_else(|| {
                    crate::scan::tag_at(weavon_core::shared::str_to(scan.text, end), at)
                })
                && tag.end <= end
            {
                return self.tag_inline(scan, at, tag, region);
            }
        }
        if let Some(r) = region {
            let inner = weavon_core::shared::str_range(scan.text, r.body, r.close);
            if tail.starts_with("{{") {
                let node = match self.wiki {
                    Wiki::Media => Inline::raw_inline(
                        Format(weavon_core::shared::text_from("mediawiki")),
                        weavon_core::shared::text_from(weavon_core::shared::str_range(
                            scan.text, at, r.end,
                        )),
                    ),
                    Wiki::Doku => return Ok(None),
                    Wiki::Creole if r.body == at + 3 => {
                        Inline::code(Attr::default(), weavon_core::shared::text_from(inner))
                    }
                    Wiki::Creole => creole_image(inner),
                    Wiki::Jira => Inline::code(Attr::default(), decode_entities(inner).into()),
                };
                return Ok(Some((r.end, Some(node))));
            }
        }
        if self.wiki == Wiki::Jira {
            if tail.starts_with("{anchor:")
                && let Some(close) = weavon_core::shared::str_from(tail, 8).find(['}', '{', '\n'])
                && tail.as_bytes().get(8 + close) == Some(&b'}')
            {
                let id = weavon_core::shared::str_range(tail, 8, 8 + close);
                return Ok(Some((
                    at + 9 + close,
                    Some(Inline::span(Attr::new(id, vec![], vec![]), vec![])),
                )));
            }
            if tail.starts_with('!')
                && let Some(close) = weavon_core::shared::str_from(tail, 1).find(['!', '\n'])
                && close > 0
                && tail.as_bytes().get(close + 1) == Some(&b'!')
            {
                let inner = weavon_core::shared::str_range(tail, 1, close + 1);
                let (url, parameters) = inner.split_once('|').unwrap_or((inner, ""));
                let mut attr = Attr::default();
                for parameter in parameters
                    .split(',')
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                {
                    if let Some((key, value)) = parameter.split_once('=') {
                        attr.attributes.push((
                            weavon_core::shared::text_from(key),
                            weavon_core::shared::text_from(value),
                        ));
                    } else {
                        attr.classes.push(weavon_core::shared::text_from(parameter));
                    }
                }
                return Ok(Some((
                    at + close + 2,
                    Some(Inline::image(attr, vec![], Target::new(url, ""))),
                )));
            }
        }
        Ok(None)
    }

    fn marked_code(
        &mut self,
        scan: &Scan<'_>,
        region: Region,
        attr: Attr,
        depth: usize,
    ) -> Result<Option<Vec<Inline>>> {
        let body = weavon_core::shared::str_range(scan.text, region.body, region.close);
        if !["''", "[[", "<br"].iter().any(|mark| body.contains(mark)) {
            return Ok(None);
        }
        let mut items = self.inlines(scan, region.body, region.close, depth)?;
        preserve_edge_space(&mut items, body);
        Ok(Some(code_runs(items, &attr)))
    }

    fn tag_inline(
        &mut self,
        scan: &Scan<'_>,
        at: usize,
        tag: crate::scan::Tag<'_>,
        region: Option<Region>,
    ) -> Result<Parsed> {
        let name = tag.name.to_ascii_lowercase();
        if self.wiki == Wiki::Media && tag.close && name == "ref" {
            return Err(crate::BoxError::from(self.ref_error(scan.text, tag.end)));
        }
        if !(self.wiki == Wiki::Media && matches!(name.as_str(), "s" | "u")) && !tag.close {
            match name.as_str() {
                "br" => return Ok(Some((tag.end, Some(Inline::LineBreak)))),
                "nowiki" if tag.single => return Ok(Some((tag.end, None))),
                "ref" if self.wiki == Wiki::Media && (tag.single || tag.attrs.contains('/')) => {
                    return Ok(Some((tag.end, Some(Inline::Note(vec![])))));
                }
                _ => {}
            }
            if let Some(r) = region {
                let body = weavon_core::shared::str_range(scan.text, r.body, r.close);
                let node = match name.as_str() {
                    "nowiki" => {
                        let content = if self.wiki == Wiki::Media {
                            decode_entities(body).into()
                        } else {
                            weavon_core::shared::text_from(body)
                        };
                        Inline::Str(content)
                    }
                    "php" if self.wiki == Wiki::Doku => Inline::raw_inline(
                        Format(weavon_core::shared::text_from("html")),
                        php(body).into(),
                    ),
                    "html" if self.wiki == Wiki::Doku => Inline::raw_inline(
                        Format(weavon_core::shared::text_from("html")),
                        weavon_core::shared::text_from(body),
                    ),
                    "latex" if self.wiki == Wiki::Doku => Inline::raw_inline(
                        Format(weavon_core::shared::text_from("latex")),
                        weavon_core::shared::text_from(body),
                    ),
                    "math" => Inline::Math(
                        MathType::InlineMath,
                        weavon_core::shared::text_from(body.trim()),
                    ),
                    "code" | "tt" | "hask" | "samp" | "var" => {
                        let mut attr = attrs(tag.attrs);
                        if let Some(class) = weavon_ast::match_name! { name.as_str(),
                            "hask" => Some("haskell"),
                            "samp" => Some("sample"),
                            "var" => Some("variable"),
                            _ => None,
                        } {
                            attr.classes.push(weavon_core::shared::text_from(class));
                        }
                        let code = Inline::code(attr, decode_entities(body).into());
                        let s = body.trim();
                        if let Some(value) = s.strip_prefix("''").and_then(|x| x.strip_suffix("''"))
                        {
                            Inline::Emph(vec![Inline::code(
                                Attr::default(),
                                weavon_core::shared::text_from(value),
                            )])
                        } else {
                            code
                        }
                    }
                    _ => return Ok(None),
                };
                return Ok(Some((r.end, Some(node))));
            }
        }
        if self.wiki == Wiki::Media
            && weavon_data::cold::contains_line(weavon_data::cold::WIKI_INLINE_TAGS, name.as_str())
        {
            return Ok(Some((
                tag.end,
                Some(Inline::raw_inline(
                    Format(weavon_core::shared::text_from("html")),
                    weavon_core::shared::text_from(weavon_core::shared::str_range(
                        scan.text, at, tag.end,
                    )),
                )),
            )));
        }
        Ok(None)
    }
}

fn container_tag(name: &str) -> Option<&'static str> {
    ["sup", "sub", "u", "del", "strike", "s", "mark", "kbd"]
        .into_iter()
        .find(|tag| name.eq_ignore_ascii_case(tag))
}

fn preserve_edge_space(items: &mut Vec<Inline>, text: &str) {
    let leading = weavon_core::shared::str_to(
        text,
        text.len() - text.trim_start_matches([' ', '\t', '\r', '\n']).len(),
    );
    let trailing =
        weavon_core::shared::str_from(text, text.trim_end_matches([' ', '\t', '\r', '\n']).len());
    if !leading.is_empty() {
        items.insert(
            0,
            if leading.contains('\n') {
                Inline::SoftBreak
            } else {
                Inline::Space
            },
        );
    }
    if !trailing.is_empty()
        && !matches!(
            items.last(),
            Some(Inline::Space | Inline::SoftBreak | Inline::LineBreak)
        )
    {
        items.push(if trailing.contains('\n') {
            Inline::SoftBreak
        } else {
            Inline::Space
        });
    }
}

fn append_code(items: &mut Vec<Inline>, text: &str) {
    if !text.is_empty() {
        items.push(Inline::code(Attr::default(), preformatted_text(text)));
    }
}

fn preformatted_text(text: &str) -> Text {
    let mut result = Text::default();
    let mut column = 0;
    for ch in decode_entities(text).chars() {
        if ch == '\t' {
            let spaces = 4 - column % 4;
            result.extend(std::iter::repeat_n('\u{00a0}', spaces));
            column += spaces;
        } else {
            result.push(if ch == ' ' { '\u{00a0}' } else { ch });
            column += 1;
        }
    }
    result
}

pub(crate) fn code_runs(items: Vec<Inline>, attr: &Attr) -> Vec<Inline> {
    let mut result = Vec::new();
    let mut run = Text::default();
    for item in items {
        let item = match item {
            Inline::Str(text) => {
                run.push_str(&text);
                continue;
            }
            Inline::Space | Inline::SoftBreak => {
                run.push(' ');
                continue;
            }
            Inline::Emph(items) => Inline::Emph(code_runs(items, attr)),
            Inline::Strong(items) => Inline::Strong(code_runs(items, attr)),
            Inline::Link(b) => {
                let (tags, items, target) = *b;
                Inline::link(tags, code_runs(items, attr), target)
            }
            item => item,
        };
        if !run.is_empty() {
            result.push(Inline::code(attr.clone(), std::mem::take(&mut run)));
        }
        result.push(item);
    }
    if !run.is_empty() {
        result.push(Inline::code(attr.clone(), run));
    }
    result
}

/// Wraps DokuWiki PHP content for HTML output.
pub(super) fn php(body: &str) -> String {
    weavon_data::concat3("<?php ", body, " ?>")
}

pub(crate) fn link(attr: Attr, content: Vec<Inline>, url: &str, title: &str) -> Inline {
    Inline::link(attr, content, Target::new(url, title))
}

fn wide(ch: char) -> bool {
    matches!(ch, '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}')
}

fn wiki_url_start(wiki: Wiki, text: &str) -> bool {
    url_start(text)
        || matches!(wiki, Wiki::Media | Wiki::Creole)
            && matches_scheme(
                text,
                &[
                    "example:", "file:", "ssh:", "git:", "geo:", "urn:", "telnet:", "gopher:",
                    "sftp:", "svn:", "sip:", "xmpp:",
                ],
            )
}

pub(crate) fn url_start(text: &str) -> bool {
    matches_scheme(
        text,
        &[
            "http://", "https://", "ftp://", "mailto:", "irc://", "file://", "news:", "tel:",
            "ftps://",
        ],
    )
}

fn matches_scheme(text: &str, schemes: &[&str]) -> bool {
    schemes.iter().any(|prefix| {
        text.split_at_checked(prefix.len())
            .is_some_and(|(start, tail)| {
                start.eq_ignore_ascii_case(prefix)
                    && tail.chars().next().is_some_and(|ch| !ch.is_whitespace())
            })
    })
}

fn url_end(text: &str) -> usize {
    url_end_with_pipe(text, false)
}

fn url_end_with_pipe(text: &str, allow_pipe: bool) -> usize {
    let mut end = 0;
    let mut parentheses = 0usize;
    for (at, c) in text.char_indices() {
        if c.is_whitespace()
            || matches!(c, '<' | '>' | '[' | ']' | '"' | '\'' | '{' | '}')
            || c == '|' && !allow_pipe
        {
            break;
        }
        if c == '(' {
            parentheses += 1;
        }
        if c == ')' {
            if parentheses == 0 {
                break;
            }
            parentheses -= 1;
        }
        end = at + c.len_utf8();
    }
    weavon_core::shared::str_to(text, end)
        .trim_end_matches(['.', ',', ':', ';', '!', '?', '|'])
        .len()
}

fn jira_emoticon(text: &str) -> Option<(usize, char)> {
    [
        ("(/)", '✔'),
        ("(x)", '❌'),
        (":D", '😃'),
        (":P", '😛'),
        (":)", '🙂'),
        (":(", '🙁'),
        (";)", '😉'),
        ("(y)", '👍'),
        ("(n)", '👎'),
    ]
    .into_iter()
    .find_map(|(code, glyph)| {
        text.strip_prefix(code)
            .filter(|tail| !tail.starts_with(char::is_alphanumeric))
            .map(|_| (code.len(), glyph))
    })
}

pub(crate) fn behavior_switch(text: &str) -> Option<&'static str> {
    [
        "__NOTOC__",
        "__FORCETOC__",
        "__TOC__",
        "__NOEDITSECTION__",
        "__NEWSECTIONLINK__",
        "__NONEWSECTIONLINK__",
        "__NOGALLERY__",
        "__HIDDENCAT__",
        "__NOINDEX__",
        "__INDEX__",
        "__STATICREDIRECT__",
        "__DISAMBIG__",
        "__NOCONTENTCONVERT__",
        "__NOCC__",
        "__NOTITLECONVERT__",
        "__NOTC__",
    ]
    .into_iter()
    .find(|switch| text.starts_with(switch))
}

fn entity(text: &str) -> Option<(usize, String)> {
    let close = text
        .as_bytes()
        .iter()
        .take(34)
        .position(|&byte| byte == b';')?;
    let name = weavon_core::shared::str_range(text, 1, close);
    let value = if let Some(number) = name.strip_prefix('#') {
        let hex = number.starts_with(['x', 'X']);
        numeric_entity(
            if hex {
                weavon_core::shared::str_from(number, 1)
            } else {
                number
            },
            hex,
        )?
        .to_string()
    } else {
        named_entity(text.at(1..=close))?.into()
    };
    Some((close + 1, value))
}

pub(crate) fn decode_entities(text: &str) -> String {
    let mut result = String::new();
    let mut at = 0;
    while at < text.len() {
        let tail = weavon_core::shared::str_from(text, at);
        if tail.starts_with('&')
            && let Some((len, value)) = entity(tail)
        {
            result.push_str(&value);
            at += len;
        } else {
            let len = char_len(tail);
            result.push_str(weavon_core::shared::str_to(tail, len));
            at += len;
        }
    }
    result
}

#[derive(Default)]
struct InlineBuffer {
    items: Vec<Inline>,
    word: Text,
}

impl InlineBuffer {
    fn flush(&mut self) {
        if !self.word.is_empty() {
            if let Some(Inline::Str(previous)) = self.items.last_mut() {
                previous.push_str(&self.word);
                self.word.clear();
            } else {
                self.items.push(Inline::Str(std::mem::take(&mut self.word)));
            }
        }
    }

    fn literal_words(&mut self, text: &str) {
        for piece in text.split_inclusive([' ', '\n', '\r', '\t']) {
            let word = piece.trim_end_matches([' ', '\n', '\r', '\t']);
            self.word.push_str(word);
            if word.len() != piece.len() {
                self.space(if piece.ends_with('\n') {
                    Inline::SoftBreak
                } else {
                    Inline::Space
                });
            }
        }
    }

    fn push(&mut self, item: Inline) {
        if let Inline::Str(text) = item {
            self.word.push_str(&text);
        } else {
            self.flush();
            self.items.push(item);
        }
    }

    fn space(&mut self, item: Inline) {
        self.flush();
        if self.items.is_empty() || matches!(self.items.last(), Some(Inline::LineBreak)) {
            return;
        }
        if matches!(self.items.last(), Some(Inline::Space | Inline::SoftBreak)) {
            if matches!(item, Inline::Space) {
                return;
            }
            self.items.pop();
        }
        self.items.push(item);
    }

    fn trim(&mut self) {
        self.flush();
        while matches!(self.items.last(), Some(Inline::Space | Inline::SoftBreak)) {
            self.items.pop();
        }
    }
}

fn wrap(mark: &str, content: Vec<Inline>) -> Inline {
    weavon_ast::match_name! { mark,
        "''" | "//" | "_" | "{_}" => Inline::Emph(content),
        "__" | "+" | "{+}" => Inline::Underline(content),
        "-" | "{-}" => Inline::Strikeout(content),
        "^" | "{^}" => Inline::Superscript(content),
        "~" | "{~}" => Inline::Subscript(content),
        "\"" => Inline::Quoted(QuoteType::DoubleQuote, content),
        _ => Inline::Strong(content),
    }
}
