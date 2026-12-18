use crate::CrateResult as Result;
use weavon_ast::{Attr, Block, Citation, CitationMode, Inline, Target};
use weavon_core::shared::words_to_inlines as plain_words;

use super::index::citation_key_char;
use super::{Token, TokenItem, token, valid_label};
use crate::reader::{Footnote, Parser, charge_bytes};
use crate::shared::{image_path, scheme};

impl Parser<'_> {
    pub(super) fn link(
        &mut self,
        raw: &str,
        description: Option<&str>,
        depth: usize,
    ) -> Result<Inline> {
        let mut url = if description.is_some()
            && let Some((prefix, tag)) = raw.split_once(':')
            && let Some(template) = self.abbreviations.get(prefix)
        {
            let (before, after, encode) = if let Some((before, after)) = template.split_once("%s") {
                (before, after, false)
            } else if let Some((before, after)) = template.split_once("%h") {
                (before, after, true)
            } else {
                (template.as_str(), "", false)
            };
            let tag_bytes = if encode {
                tag.bytes().try_fold(0usize, |size, byte| {
                    size.checked_add(if uri_unreserved(byte) { 1 } else { 3 })
                })
            } else {
                Some(tag.len())
            };
            let size = tag_bytes
                .and_then(|size| size.checked_add(before.len()))
                .and_then(|size| size.checked_add(after.len()))
                .ok_or_else(|| crate::parse_err("Org link expansion exceeds the size limit."))?;
            charge_bytes(
                &mut self.used_bytes,
                size as u64,
                self.context.limits.max_input_size,
            )?;
            let mut expanded = String::with_capacity(size);
            expanded.push_str(before);
            if encode {
                weavon_core::shared::percent_encode(tag, b"-._~", &mut expanded);
            } else {
                expanded.push_str(tag);
            }
            expanded.push_str(after);
            expanded
        } else {
            raw.into()
        };
        if let Some(file) = url.strip_prefix("file:") {
            url = file.into();
        } else if self.targets.contains(&url) {
            url.insert(0, '#');
        } else if !scheme_candidate(&url)
            && !url.starts_with(['#', '/'])
            && !url.starts_with("./")
            && !url.starts_with("../")
        {
            let content = match description {
                Some(desc) => self.link_description(desc, depth)?,
                None => vec![Inline::Str(weavon_core::shared::text_from(raw))],
            };
            return Ok(Inline::span(
                Attr::new(
                    "",
                    vec![weavon_core::shared::text_from("spurious-link")],
                    vec![(
                        weavon_core::shared::text_from("target"),
                        weavon_core::shared::text_from(raw),
                    )],
                ),
                vec![Inline::Emph(content)],
            ));
        }
        if url.starts_with('/') {
            url.insert_str(0, "file://");
        } else if drive_path(&url) {
            url.insert_str(0, "file:///");
        }
        if description.is_none() && image_path(&url) {
            return Ok(Inline::image(Attr::default(), vec![], Target::new(url, "")));
        }
        let content = if let Some(desc) = description {
            if (desc.starts_with("file:")
                || scheme_candidate(desc)
                || desc.starts_with("./")
                || desc.starts_with('/'))
                && image_path(desc)
                && !desc.contains(char::is_whitespace)
            {
                vec![self.link(desc, None, depth + 1)?]
            } else {
                self.link_description(desc, depth)?
            }
        } else {
            vec![Inline::Str(weavon_core::shared::text_from(raw))]
        };
        Ok(Inline::link(Attr::default(), content, Target::new(url, "")))
    }

    fn link_description(&mut self, desc: &str, depth: usize) -> Result<Vec<Inline>> {
        if desc.trim().is_empty() {
            return Ok(vec![Inline::Space]);
        }
        self.inlines(&desc.replace('\n', " "), depth + 1)
    }

    pub(super) fn footnote(
        &mut self,
        inside: &str,
        tail: &str,
        pos: usize,
        close: usize,
        depth: usize,
    ) -> Result<Token> {
        if self.setting("f", "t") == "nil" {
            return Ok(Some((close + 1, TokenItem::Skip)));
        }
        let (label, definition) = inside
            .split_once(':')
            .map_or((inside, None), |(label, body)| (label, Some(body)));
        if valid_label(label) && !self.active_notes.iter().any(|key| key == label) {
            let explicit = definition.map(|body| Footnote::Inline(body.into()));
            let reference = explicit.is_none();
            if let Some(body) = explicit.or_else(|| {
                self.notes
                    .iter()
                    .find(|(k, _)| k == label)
                    .map(|(_, v)| v.clone())
            }) {
                if reference {
                    self.charge(body.text().len() as u64)?;
                }
                if !label.is_empty() {
                    self.active_notes.push(label.into());
                }
                let result = match &body {
                    Footnote::Inline(body) => self
                        .inlines_before(body, Some(']'), depth + 1)
                        .map(|text| vec![Block::Para(text)]),
                    Footnote::Blocks {
                        body,
                        blank_or_end_after,
                    } => {
                        let outer = std::mem::replace(&mut self.in_plain_item, false);
                        let outer_blank_or_end =
                            std::mem::replace(&mut self.blank_or_end_after, *blank_or_end_after);
                        let lines = body.lines().collect::<Vec<_>>();
                        let blocks =
                            self.source_blocks(&lines, depth + 1, false, false, None, false);
                        self.in_plain_item = outer;
                        self.blank_or_end_after = outer_blank_or_end;
                        blocks
                    }
                };
                if !label.is_empty() {
                    self.active_notes.pop();
                }
                return Ok(token(close + 1, Inline::Note(result?)));
            }
        }
        Ok(token(
            close + 1,
            Inline::Str(weavon_core::shared::text_from(weavon_core::shared::str_to(
                tail,
                close + 1 - pos,
            ))),
        ))
    }

    pub(super) fn citation(&mut self, raw: &str, depth: usize) -> Result<Option<Inline>> {
        let text = raw.get(5..raw.len() - 1).unwrap_or_default();
        let style_end = text
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '/'))
            .unwrap_or(text.len());
        let style = weavon_core::shared::str_to(text, style_end);
        let Some(body) = weavon_core::shared::str_from(text, style_end).strip_prefix(':') else {
            return Ok(None);
        };
        let style = style
            .strip_prefix('/')
            .unwrap_or(style)
            .split('/')
            .next()
            .unwrap_or_default();
        let mode = weavon_ast::match_name! { style,
            "t" | "text" => CitationMode::AuthorInText,
            "na" | "noauthor" => CitationMode::SuppressAuthor,
            "" | "a" | "author" | "n" | "nocite" | "b" | "bare" | "c" | "caps" | "f" => {
                CitationMode::NormalCitation
            },
            _ => return Ok(None),
        };
        let mut citations = Vec::new();
        let mut common_prefix = "";
        let mut common_suffix = "";
        for part in body.split(';') {
            let Some((before, after)) = part.split_once('@') else {
                if citations.is_empty() {
                    common_prefix = part.trim();
                } else {
                    common_suffix = part.trim();
                }
                continue;
            };
            let end = after.find(|c| !citation_key_char(c)).unwrap_or(after.len());
            let (key, suffix) = after.split_at(end);
            if key.is_empty() {
                return Ok(None);
            }
            let mut prefix = if citations.is_empty() {
                self.inlines(common_prefix, depth + 1)?
            } else {
                vec![]
            };
            prefix.extend(self.inlines(before, depth + 1)?);
            let mode = if citations.is_empty() {
                mode
            } else {
                CitationMode::NormalCitation
            };
            let mut affix = self.inlines(suffix, depth + 1)?;
            if mode != CitationMode::AuthorInText
                && !affix.is_empty()
                && suffix.starts_with(char::is_whitespace)
            {
                affix.insert(0, Inline::Space);
            }
            if !affix.is_empty() && suffix.ends_with(char::is_whitespace) {
                affix.push(Inline::Space);
            }
            citations.push(Citation {
                id: weavon_core::shared::text_from(key),
                prefix,
                suffix: affix,
                mode,
                note_num: 0,
                hash: 0,
            });
        }
        let Some(last) = citations.last_mut() else {
            return Ok(None);
        };
        if !common_suffix.is_empty() {
            last.suffix.push(Inline::Space);
            last.suffix.extend(self.inlines(common_suffix, depth + 1)?);
        }
        Ok(Some(Inline::cite(citations, plain_words(raw))))
    }
}

/// Reads an org-ref citation link such as `cite:&key1,key2`.
pub(super) fn org_ref_citation(tail: &str) -> Option<(usize, Inline)> {
    // The command is a short ASCII word, so the colon search stops early.
    let length = tail
        .find(|c: char| !(c.is_ascii_lowercase() || c == '*'))
        .filter(|&length| weavon_core::shared::str_from(tail, length).starts_with(':'))?;
    let command = weavon_core::shared::str_to(tail, length);
    let mode = weavon_ast::match_name! { command,
        "cite" | "citet" | "citet*" => CitationMode::AuthorInText,
        "citep" | "citep*" => CitationMode::NormalCitation,
        "citeyear" => CitationMode::SuppressAuthor,
        _ => return None,
    };
    let mut citations = Vec::new();
    let mut end = command.len() + 1;
    loop {
        let item = weavon_core::shared::str_from(tail, end);
        let key = item.strip_prefix('&').unwrap_or(item);
        let run = key
            .find(|c: char| !(c.is_alphanumeric() || "_-:./".contains(c)))
            .unwrap_or(key.len());
        let id =
            weavon_core::shared::str_to(key, run).trim_end_matches(|c: char| !c.is_alphanumeric());
        if id.is_empty() {
            break;
        }
        citations.push(Citation {
            id: weavon_core::shared::text_from(id),
            prefix: vec![],
            suffix: vec![],
            mode,
            note_num: 0,
            hash: 0,
        });
        end += item.len() - key.len() + id.len();
        if !weavon_core::shared::str_from(tail, end).starts_with(',') {
            break;
        }
        let next = weavon_core::shared::str_from(tail, end + 1)
            .strip_prefix('&')
            .unwrap_or(weavon_core::shared::str_from(tail, end + 1));
        if !next.starts_with(|c: char| c.is_alphanumeric() || "_-:./".contains(c)) {
            break;
        }
        end += 1;
    }
    (!citations.is_empty()).then(|| {
        (
            end,
            Inline::cite(
                citations,
                vec![Inline::Str(weavon_core::shared::text_from(
                    weavon_core::shared::str_to(tail, end),
                ))],
            ),
        )
    })
}

fn scheme_candidate(url: &str) -> bool {
    url.as_bytes()
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric() || b"+.-".contains(byte))
        .count()
        .checked_add(1)
        .and_then(|end| url.get(..end))
        .is_some_and(scheme)
}

pub(super) fn standard_uri(text: &str) -> bool {
    let Some(colon) = text.bytes().take(24).position(|byte| byte == b':') else {
        return false;
    };
    let Some(scheme) = text.get(..colon) else {
        return false;
    };
    weavon_data::cold::contains_line(weavon_data::cold::ORG_SCHEMES, &scheme.to_ascii_lowercase())
}

pub(super) fn bare_uri(text: &str) -> Option<&str> {
    if !standard_uri(text)
        || text.split_once(':').is_some_and(|(scheme, path)| {
            scheme.eq_ignore_ascii_case("file") && path.starts_with("../")
        })
    {
        return None;
    }
    let mut open_brackets = 0usize;
    let mut chars = text.char_indices().peekable();
    let mut end = text.len();
    while let Some((pos, c)) = chars.next() {
        if c.is_whitespace() || "<>\"".contains(c) {
            end = pos;
            break;
        }
        if c == ']' && open_brackets > 0 {
            open_brackets -= 1;
        } else if matches!(c, '[' | ']') {
            if chars
                .peek()
                .is_none_or(|&(_, next)| next.is_whitespace() || "[]<>\".,;:?!".contains(next))
            {
                end = pos;
                break;
            }
            open_brackets += usize::from(c == '[');
        }
    }
    let mut url =
        weavon_core::shared::str_to(text, end).trim_end_matches(['.', ',', ';', ':', '?', '!']);
    if url.ends_with(')') {
        let closing = url.bytes().filter(|&b| b == b')').count();
        let opening = url.bytes().filter(|&b| b == b'(').count();
        let trailing = url.len() - url.trim_end_matches(')').len();
        url = weavon_core::shared::str_to(
            url,
            url.len() - closing.saturating_sub(opening).min(trailing),
        );
    }
    (!url.ends_with("://") && scheme(url)).then_some(url)
}

/// Returns `true` for an absolute Windows path such as `d:/notes.org`.
fn drive_path(url: &str) -> bool {
    let bytes = url.as_bytes();
    bytes.len() > 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

fn uri_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-._~".contains(&byte)
}

pub(super) fn valid_target(target: &str) -> bool {
    !target.is_empty()
        && !target
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '<' | '>'))
}
