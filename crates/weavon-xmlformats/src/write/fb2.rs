use weavon_archive::media::{base64_encode, decode_data_uri, mime_from_extension};
use weavon_ast::slicing::EditExt as _;
use weavon_ast::{Block, ListAttributes, MetaValue, Pandoc, Target};
use weavon_core::{LogMessage, Result, shared::stringify_meta};
use weavon_layout::{Doc, hcat, literal};

use super::{Write, compact_tag, empty_tag, limit_error, marker, meta_items, tagged};

impl Write<'_> {
    pub(super) fn fb2_image(&mut self, target: &Target, alt: &str, block: bool) -> Result<Doc> {
        let limit = self.remaining_media;
        let fallback = |writer: &mut Self| {
            Ok(if block {
                compact_tag("p", "", writer.esc(alt))
            } else {
                writer.esc(alt)
            })
        };
        let mut missing_name = None;
        let resource = if let Some(item) = self.context.media.get(&target.url) {
            if item.contents.len() > limit {
                return Err(limit_error("FB2 embedded media size", limit));
            }
            Some((item.mime_type.to_string(), item.contents.clone()))
        } else if target.url.starts_with("data:") {
            decode_data_uri(&target.url, limit as u64)
        } else {
            let mode = self.context.compat_mode();
            let classified = weavon_core::local_resource(&target.url, mode);
            let name = match &classified {
                weavon_core::LocalResource::Path(name)
                | weavon_core::LocalResource::FileUri { path: name, .. } => name.as_str(),
                weavon_core::LocalResource::InvalidFileUri => {
                    self.context
                        .report(LogMessage::resource_not_found(&target.url, &target.url));
                    return fallback(self);
                }
                weavon_core::LocalResource::InvalidScheme => {
                    self.context.report(LogMessage::http_error(
                        &target.url,
                        &target.url,
                        &weavon_core::invalid_scheme_message(&target.url),
                    ));
                    return fallback(self);
                }
            };
            let paths = self.context.state.resource_path.clone();
            let candidates: Vec<String> = if name.starts_with('/')
                || std::path::Path::new(name).is_absolute()
                || paths.is_empty()
            {
                vec![name.to_owned()]
            } else {
                paths
                    .into_iter()
                    .map(|base| {
                        if base == "." || base.is_empty() {
                            name.to_owned()
                        } else {
                            weavon_data::concat3(base.trim_end_matches(['/', '\\']), "/", name)
                        }
                    })
                    .collect()
            };
            let bytes = candidates
                .into_iter()
                .filter_map(|path| self.context.read_file_limited(&path, limit).ok())
                .next();
            if let Some(bytes) = bytes {
                let mime_src = classified.mime_source(&target.url, mode);
                let detected = mime_from_extension(mime_src);
                if detected.is_none()
                    && mode.is_compat()
                    && matches!(classified, weavon_core::LocalResource::FileUri { .. })
                {
                    self.context
                        .report(LogMessage::CouldNotDetermineMimeType(target.url.clone()));
                    return fallback(self);
                }
                Some((
                    detected.unwrap_or("application/octet-stream").to_owned(),
                    bytes,
                ))
            } else {
                missing_name = Some(name.to_owned());
                None
            }
        };
        let Some((mime, bytes)) = resource else {
            let reported = missing_name.as_deref().unwrap_or(&target.url);
            self.context
                .report(LogMessage::resource_not_found(&target.url, reported));
            return fallback(self);
        };
        let encoded_size = bytes
            .len()
            .div_ceil(3)
            .checked_mul(4)
            .filter(|size| *size <= self.remaining_encoded_media)
            .ok_or_else(|| limit_error("FB2 encoded media size", self.remaining_encoded_media))?;
        self.remaining_media -= bytes.len();
        self.remaining_encoded_media -= encoded_size;
        let key = weavon_data::prefix_u64("image", (self.binaries.len() + 1) as u64);
        let binary_attrs = self.attr("id", &key) + &self.attr("content-type", &mime);
        self.binaries.push(compact_tag(
            "binary",
            &binary_attrs,
            literal(base64_encode(&bytes)),
        ));
        let mut attrs = self.attr("l:href", &weavon_data::concat2("#", &key))
            + &self.attr(
                "l:type",
                if block {
                    "imageType"
                } else {
                    "inlineImageType"
                },
            );
        if !alt.is_empty() {
            attrs.push_str(&self.attr("alt", alt));
        }
        if !target.title.is_empty() {
            attrs.push_str(&self.attr("title", &target.title));
        }
        Ok(empty_tag("image", &attrs))
    }

    pub(super) fn fb2(&mut self, doc: &Pandoc, blocks: &[Block]) -> Result<String> {
        let mut info = Vec::new();
        let genre = doc
            .meta
            .get("genre")
            .map(stringify_meta)
            .unwrap_or_else(|| weavon_core::shared::text_from("unrecognised"));
        info.push(compact_tag("genre", "", self.esc(&genre)));
        if let Some(authors) = doc.meta.get("author") {
            for value in meta_items(authors) {
                let text = stringify_meta(value);
                let words: Vec<_> = text.split_whitespace().collect();
                let fields = match words.as_slice() {
                    [] => Doc::default(),
                    [one] => tagged("nickname", "", self.esc(one)),
                    [first, middle @ .., last] => {
                        let middle = if middle.is_empty() {
                            Doc::default()
                        } else {
                            tagged("middle-name", "", self.esc(&middle.join(" ")))
                        };
                        tagged("first-name", "", self.esc(first))
                            + middle
                            + tagged("last-name", "", self.esc(last))
                    }
                };
                info.push(compact_tag("author", "", fields));
            }
        }
        let title = match doc.meta.get("title") {
            Some(MetaValue::MetaInlines(title)) => self.inlines(title)?,
            Some(other) => self.esc(&stringify_meta(other)),
            None => Doc::default(),
        };
        if !title.is_empty() {
            info.push(tagged("book-title", "", title.clone()));
        }
        if let Some(MetaValue::MetaBlocks(abstract_)) = doc.meta.get("abstract") {
            info.push(compact_tag("annotation", "", self.blocks(abstract_, 0)?));
        }
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> writes no keywords. Native mode writes the items of a
        // list with a comma between them, the usual form in FB2 files.
        if self.opts.native_features
            && let Some(value) = doc.meta.get("keywords")
        {
            let keywords = match value {
                MetaValue::MetaList(items) => items
                    .iter()
                    .map(|item| stringify_meta(item).trim().to_owned())
                    .filter(|item| !item.is_empty())
                    .collect::<Vec<_>>()
                    .join(", "),
                other => stringify_meta(other).to_string(),
            };
            if !keywords.is_empty() {
                info.push(compact_tag("keywords", "", self.esc(&keywords)));
            }
        }
        for key in ["date", "lang"] {
            if let Some(value) = doc.meta.get(key) {
                info.push(compact_tag(key, "", self.esc(&stringify_meta(value))));
            }
        }
        let description = tagged(
            "description",
            "",
            tagged("title-info", "", hcat(info))
                + literal("<document-info><program-used>pandoc</program-used></document-info>"),
        );
        let split = blocks
            .iter()
            .position(|b| matches!(b, Block::Div(b) if b.0.has_class("section")))
            .unwrap_or(blocks.len());
        let (intro, sections) = blocks.split_at(split);
        let intro = if intro.is_empty() {
            Doc::default()
        } else {
            tagged("section", "", self.blocks(intro, 0)?)
        };
        let body = tagged(
            "body",
            "",
            tagged("title", "", compact_tag("p", "", title)) + intro + self.blocks(sections, 0)?,
        );
        let notes = if self.notes.is_empty() {
            Doc::default()
        } else {
            tagged(
                "body",
                " name=\"notes\"",
                hcat(std::mem::take(&mut self.notes)),
            )
        };
        let binaries = hcat(self.binaries.drain(..).rev());
        let root = tagged(
            "FictionBook",
            " xmlns=\"http://www.gribuser.ru/xml/fictionbook/2.0\" xmlns:l=\"http://www.w3.org/1999/xlink\"",
            description + body + notes + binaries,
        );
        let mut xml = (literal("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n") + root).render(None);
        xml.push('\n');
        Ok(xml)
    }

    fn charge_fb2_layout(&mut self, bytes: usize) -> Result<()> {
        self.fb2_layout_left = self.fb2_layout_left.checked_sub(bytes).ok_or_else(|| {
            limit_error(
                "FB2 list and definition prefix size",
                usize::try_from(self.context.limits.max_input_size).unwrap_or(usize::MAX),
            )
        })?;
        Ok(())
    }

    pub(super) fn fb2_prefix(&mut self, spaces: usize) -> Result<Doc> {
        self.charge_fb2_layout(spaces.saturating_mul('\u{a0}'.len_utf8()))?;
        Ok(literal("\u{a0}".repeat(spaces)))
    }

    pub(super) fn fb2_list(
        &mut self,
        attrs: Option<ListAttributes>,
        items: &[Vec<Block>],
        level: usize,
        marker_path: &mut String,
    ) -> Result<Doc> {
        let mut result = Vec::new();
        let loose = items
            .iter()
            .flatten()
            .any(|block| matches!(block, Block::Para(_)));
        for (i, blocks) in items.iter().enumerate() {
            let prefix = attrs.map_or_else(
                || "•".into(),
                |a| marker(a.start.saturating_add(i as i64), a),
            );
            let parent_len = marker_path.len();
            marker_path.push_str(&prefix);
            marker_path.push('\u{a0}');
            for (index, block) in blocks.iter().enumerate() {
                if index > 0 && loose {
                    result.push(empty_tag("empty-line", ""));
                }
                let rendered = match block {
                    Block::Plain(lines) | Block::Para(lines) => {
                        let leading = if index == 0 {
                            self.charge_fb2_layout(marker_path.len())?;
                            literal(marker_path.as_str())
                        } else {
                            self.fb2_prefix(marker_path.chars().count())?
                        };
                        tagged("p", "", leading + self.inlines(lines)?)
                    }
                    Block::BulletList(items) => self.fb2_list(None, items, level, marker_path)?,
                    Block::OrderedList(b) => {
                        let (a, items) = &**b;
                        self.fb2_list(Some(*a), items, level, marker_path)?
                    }
                    _ => self.block(block, level)?,
                };
                result.push(rendered);
            }
            marker_path.truncate_at(parent_len);
            if loose && matches!(blocks.last(), Some(Block::Para(_))) {
                result.push(empty_tag("empty-line", ""));
            }
        }
        Ok(hcat(result))
    }
}
