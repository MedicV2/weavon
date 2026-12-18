use crate::CrateResult as Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Block, Inline, Target};
use weavon_core::shared::stringify;

use super::{Parsed, link, preserve_edge_space, url_end, url_end_with_pipe, url_start};
use crate::Wiki;
use crate::reader::Parser;
use crate::scan::{Region, Scan};

impl Parser<'_> {
    pub(super) fn reference(
        &mut self,
        scan: &Scan<'_>,
        mut region: Region,
        mut depth: usize,
    ) -> Result<Parsed> {
        let end = region.end;
        let mut nested = 0;
        while !scan.ref_definition_lines.contains_key(&region.body)
            && scan
                .tags
                .get(&region.body)
                .is_some_and(|tag| tag.name.eq_ignore_ascii_case("ref"))
            && let Some(inner) = scan.region(region.body, region.close)
            && inner.end == region.close
        {
            // A note that contains only another note needs no block parser frame.
            depth += 1;
            self.depth(depth)?;
            nested += 1;
            region = inner;
        }
        let body = weavon_core::shared::str_range(scan.text, region.body, region.close);
        let mut content =
            if let Some(&(first_close, next_line)) = scan.ref_definition_lines.get(&region.body) {
                let mut blocks = self.block_range(scan, region.body, first_close, depth)?;
                blocks.extend(self.block_range(scan, next_line, region.close, depth)?);
                blocks
            } else if body.starts_with([' ', '\t'])
                && self.logical_line(scan, region.body, region.close) == region.close
            {
                vec![Block::Plain(self.inlines(
                    scan,
                    region.body,
                    region.close,
                    depth,
                )?)]
            } else {
                self.block_range(scan, region.body, region.close, depth)?
            };
        if let [Block::Para(items)] = content.as_mut_slice() {
            content = vec![Block::Plain(std::mem::take(items))];
        }
        for _ in 0..nested {
            content = vec![Block::Plain(vec![Inline::Note(content)])];
        }
        Ok(Some((end, Some(Inline::Note(content)))))
    }

    pub(super) fn doku_link(&mut self, scan: &Scan<'_>, r: Region, depth: usize) -> Result<Parsed> {
        let fields = scan.split(r.body, r.close, "|");
        let name = weavon_core::shared::str_range(scan.text, r.body, fields.at(0).1).trim();
        let label = fields.get(1).copied();
        let url = doku_target(name);
        let label = if let Some((start, stop)) = label.filter(|(a, b)| a != b) {
            if url_start(weavon_core::shared::str_range(scan.text, start, stop))
                && url_end(weavon_core::shared::str_range(scan.text, start, stop)) == stop - start
            {
                vec![Inline::Str(weavon_core::shared::text_from(
                    weavon_core::shared::str_range(scan.text, start, stop),
                ))]
            } else {
                self.inlines(scan, start, stop, depth)?
            }
        } else {
            vec![Inline::Str(weavon_core::shared::text_from(url.as_str()))]
        };
        Ok(Some((r.end, Some(link(Attr::default(), label, &url, "")))))
    }

    pub(super) fn media_link(
        &mut self,
        scan: &Scan<'_>,
        r: Region,
        end: usize,
        depth: usize,
    ) -> Result<Parsed> {
        let fields = scan.split(r.body, r.close, "|");
        let name = weavon_core::shared::str_range(scan.text, r.body, fields.at(0).1).trim();
        let label = fields.get(1).copied();
        if let Some(image) =
            self.media_image(scan, r, name, fields.get(1..).unwrap_or_default(), depth)?
        {
            return Ok(Some((r.end, Some(image))));
        }
        let mut label = if let Some((start, stop)) = label {
            if start == stop
                && let Some((_, suffix)) = name.split_once(':')
            {
                vec![Inline::Str(weavon_core::shared::text_from(suffix))]
            } else {
                let stop = if fields.len() > 2 { r.close } else { stop };
                let mut label = self.inlines(scan, start, stop, depth)?;
                preserve_edge_space(
                    &mut label,
                    weavon_core::shared::str_range(scan.text, start, stop),
                );
                label
            }
        } else {
            name.split_whitespace()
                .enumerate()
                .flat_map(|(index, word)| {
                    (index != 0)
                        .then_some(Inline::Space)
                        .into_iter()
                        .chain(std::iter::once(Inline::Str(
                            weavon_core::shared::text_from(word),
                        )))
                })
                .collect()
        };
        let suffix: usize = weavon_core::shared::str_range(scan.text, r.end, end)
            .chars()
            .take_while(|c| c.is_alphabetic())
            .map(char::len_utf8)
            .sum();
        let title = stringify(&label);
        if suffix > 0 {
            let suffix = weavon_core::shared::str_range(scan.text, r.end, r.end + suffix);
            match label.last_mut() {
                Some(Inline::Str(text)) => text.push_str(suffix),
                _ => label.push(Inline::Str(weavon_core::shared::text_from(suffix))),
            }
        }
        let target = name.split_whitespace().collect::<Vec<_>>().join("_");
        let node = link(
            Attr::new("", vec![weavon_core::shared::text_from("wikilink")], vec![]),
            label,
            &target,
            &title,
        );
        if name
            .get(..9)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("category:"))
        {
            self.categories.push(node);
            Ok(Some((r.end, None)))
        } else {
            Ok(Some((r.end + suffix, Some(node))))
        }
    }

    fn media_image(
        &mut self,
        scan: &Scan<'_>,
        r: Region,
        name: &str,
        modifiers: &[(usize, usize)],
        depth: usize,
    ) -> Result<Option<Inline>> {
        if !name.starts_with(':')
            && let Some((prefix, file)) = name.split_once(':')
            && weavon_ast::is_name!(
                prefix.to_ascii_lowercase().as_str(),
                "file" | "image" | "archivo"
            )
        {
            let mut attr = Attr::default();
            let mut caption = None;
            let keywords = weavon_data::cold::get(weavon_data::cold::WIKI_IMG_KEYWORDS);
            for &(start, end) in modifiers {
                let field = weavon_core::shared::str_range(scan.text, start, end);
                if let Some(size) = field.strip_suffix("px")
                    && dimensions(&mut attr, size)
                {
                    continue;
                }
                if weavon_data::cold::contains_line(weavon_data::cold::WIKI_IMG_KEYWORDS, field)
                    || ["alt=", "link=", "page=", "class=", "lang="]
                        .iter()
                        .any(|key| field.starts_with(key))
                {
                    continue;
                }
                if keywords.lines().any(|keyword| field.starts_with(keyword)) {
                    return Ok(None);
                }
                caption = Some((start, r.close));
                break;
            }
            let file = file.trim().replace(' ', "_");
            let content = if let Some((start, end)) = caption {
                let mut content = self.inlines(scan, start, end, depth)?;
                preserve_edge_space(
                    &mut content,
                    weavon_core::shared::str_range(scan.text, start, end),
                );
                content
            } else {
                vec![Inline::Str(weavon_core::shared::text_from(file.as_str()))]
            };
            let title = stringify(&content);
            return Ok(Some(Inline::image(attr, content, Target::new(file, title))));
        }
        Ok(None)
    }

    pub(super) fn external_link(
        &mut self,
        scan: &Scan<'_>,
        r: Region,
        depth: usize,
    ) -> Result<Parsed> {
        let inner = weavon_core::shared::str_range(scan.text, r.body, r.close);
        let mut attr = Attr::default();
        let (url, content) = if self.wiki == Wiki::Jira {
            let (label, target) = inner.rsplit_once('|').unwrap_or((inner, inner));
            if !url_start(target) && !target.starts_with(['#', '^', '~']) {
                return Ok(None);
            }
            let label = if label == target {
                let label = label.strip_prefix("mailto:").unwrap_or(label);
                vec![Inline::Str(weavon_core::shared::text_from(
                    label.trim_start_matches('^'),
                ))]
            } else {
                self.inlines(scan, r.body, r.body + label.len(), depth)?
            };
            if target.starts_with('^') {
                attr.classes
                    .push(weavon_core::shared::text_from("attachment"));
            } else if target.starts_with('~') {
                attr.classes
                    .push(weavon_core::shared::text_from("user-account"));
            }
            (target.trim_start_matches('^'), label)
        } else {
            if !url_start(inner) {
                return Ok(None);
            }
            let size = url_end_with_pipe(inner, self.wiki == Wiki::Media);
            let url = weavon_core::shared::str_to(inner, size);
            let rest = weavon_core::shared::str_from(inner, size);
            if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
                return Ok(None);
            }
            let label = if rest.trim().is_empty() {
                self.external_count += 1;
                vec![Inline::Str(self.external_count.to_string().into())]
            } else {
                self.inlines(scan, r.body + size, r.close, depth)?
            };
            (url, label)
        };
        let target = if self.wiki == Wiki::Media {
            std::borrow::Cow::Owned(url.replace('|', "%7C"))
        } else {
            std::borrow::Cow::Borrowed(url)
        };
        Ok(Some((r.end, Some(link(attr, content, &target, "")))))
    }

    pub(super) fn doku_image(
        &mut self,
        scan: &Scan<'_>,
        r: Region,
        depth: usize,
    ) -> Result<Inline> {
        let inner = weavon_core::shared::str_range(scan.text, r.body, r.close);
        let (path, label) = inner.split_once('|').unwrap_or((inner, ""));
        let mut attr = Attr::default();
        match (path.starts_with(' '), path.ends_with(' ')) {
            (true, true) => attr
                .classes
                .push(weavon_core::shared::text_from("align-center")),
            (true, false) => attr
                .classes
                .push(weavon_core::shared::text_from("align-right")),
            (false, true) => attr
                .classes
                .push(weavon_core::shared::text_from("align-left")),
            _ => {}
        }
        let path = path.trim();
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        if !query.is_empty() {
            dimensions(&mut attr, query.split('&').next().unwrap_or(""));
            attr.attributes.push((
                weavon_core::shared::text_from("query"),
                weavon_core::shared::text_owned(weavon_data::concat2("?", query)),
            ));
        }
        let caption = if label.is_empty() {
            let name = path.rsplit([':', '/']).next().unwrap_or(path);
            vec![Inline::Str(weavon_core::shared::text_from(name))]
        } else {
            self.inlines(scan, r.close - label.len(), r.close, depth)?
        };
        Ok(Inline::image(
            attr,
            caption,
            Target::new(doku_target(path), ""),
        ))
    }
}

pub(super) fn creole_link(scan: &Scan<'_>, r: Region) -> Parsed {
    let inner = weavon_core::shared::str_range(scan.text, r.body, r.close);
    let (target, label) = inner.split_once('|').unwrap_or((inner, inner));
    let label_start = r.close - label.len();
    let item = if label.starts_with("{{")
        && !label.starts_with("{{{")
        && let Some(image) = scan
            .region(label_start, r.close)
            .filter(|image| image.end == r.close)
    {
        creole_image(weavon_core::shared::str_range(
            scan.text,
            image.body,
            image.close,
        ))
    } else {
        Inline::Str(weavon_core::shared::text_from(label))
    };
    Some((r.end, Some(link(Attr::default(), vec![item], target, ""))))
}

pub(super) fn creole_image(text: &str) -> Inline {
    let (path, label) = text.split_once('|').unwrap_or((text, ""));
    Inline::image(
        Attr::default(),
        vec![Inline::Str(weavon_core::shared::text_from(label))],
        Target::new(path, ""),
    )
}

pub(super) fn angle_email(text: &str) -> Option<&str> {
    let text = text.strip_prefix('<')?;
    let end = text.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '|' | ':'))?;
    if text.as_bytes().get(end).copied().unwrap_or(0) != b'>' {
        return None;
    }
    let address = weavon_core::shared::str_to(text, end);
    let (local, domain) = address.split_once('@')?;
    (local.split('.').all(|part| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_alphanumeric() || "!#$%&'*+-/=?^_`{}~".contains(c))
    }) && domain.split('.').all(|part| {
        part.ends_with(char::is_alphanumeric)
            && part.chars().all(|c| c.is_alphanumeric() || c == '-')
    }))
    .then_some(address)
}

fn doku_target(path: &str) -> String {
    if url_start(path) || !path.contains(':') {
        path.into()
    } else if let Some(path) = path.strip_prefix(".:") {
        path.replace(':', "/")
    } else if let Some(path) = path.strip_prefix(':') {
        weavon_data::concat2("/", &(path.replace(':', "/")))
    } else {
        weavon_data::concat2("/", &(path.replace(':', "/")))
    }
}

fn dimensions(attr: &mut Attr, size: &str) -> bool {
    let (width, height) = size.split_once('x').unwrap_or((size, ""));
    let number = |value: &str| !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
    if !(number(width) || width.is_empty() && number(height))
        || !height.is_empty() && !number(height)
    {
        return false;
    }
    for (key, value) in [("width", width), ("height", height)] {
        if !value.is_empty() {
            attr.attributes.push((
                weavon_core::shared::text_from(key),
                weavon_core::shared::text_from(value),
            ));
        }
    }
    true
}
