//! Finds and replaces the sensitive text of a document.

use std::collections::{BTreeMap, HashMap};
use weavon_core::shared::IntoText;

use weavon_ast::walk::{self, VisitorMut};
use weavon_ast::{Attr, Block, Inline, MetaValue, Pandoc, Text};
use weavon_core::FormatId;

use crate::MediaBag;
use crate::shared::{
    IdentifierSet, auto_identifier, commonmark_auto_identifier, str_from, str_range, stringify,
    text_from,
};

use super::image_metadata::{ImageScrubber, PNG_SIGNATURE, strip_gif, strip_jpeg, strip_png};
use super::pii::{
    best_match, email, email_local, merge_hits, normalize_obfuscated, percent_decoded, pii_matches,
    uri_credentials, word,
};
use super::secrets::{credential_key, has_doc_aws_context, secret};
use super::terms::{Atom, Terms, glob_matches};
use super::{
    Category, Hit, METADATA, RedactProfile, Scrubber, cleanup_after_inline_redaction,
    collaboration, raw_fragments, rewrite_raw_fragments, table_rows, visit_anchors,
};

impl Scrubber<'_> {
    /// Returns the sensitive spans of `text`. The detectors also read the
    /// percent-decoded text, so `alice%40example.com` in a URL is found.
    pub(super) fn hits(&mut self, text: &str) -> Vec<Hit> {
        self.hits_except(text, |_, _| false)
    }

    /// Returns the spans of [`Self::hits`] without each span of the decoded
    /// text for which `skip` gives `true`.
    fn hits_except(&mut self, text: &str, skip: impl Fn(usize, usize) -> bool) -> Vec<Hit> {
        let mut hits = self.plain_hits(text);
        if let Some((normalized, starts, ends)) = normalize_obfuscated(text) {
            for (start, end, category) in self.plain_hits(&normalized) {
                if start < end
                    && let (Some(&orig_start), Some(&orig_end)) =
                        (starts.get(start), ends.get(end - 1))
                    && !skip(orig_start, orig_end)
                {
                    hits.push((orig_start, orig_end, category));
                }
            }
        }
        let mut decoded = text.to_owned();
        let mut origin: Vec<usize> = (0..=text.len()).collect();
        // Two rounds also decode a double-encoded value such as `%2540`.
        for _ in 0..2 {
            let Some((next, next_origin)) = percent_decoded(&decoded) else {
                break;
            };
            origin = next_origin
                .into_iter()
                .map(|at| origin.get(at).copied().unwrap_or(0))
                .collect();
            decoded = next;
            let mut found = self.plain_hits(&decoded);
            if let Some((normalized, starts, ends)) = normalize_obfuscated(&decoded) {
                for (start, end, category) in self.plain_hits(&normalized) {
                    if start < end
                        && let (Some(&orig_start), Some(&orig_end)) =
                            (starts.get(start), ends.get(end - 1))
                    {
                        found.push((orig_start, orig_end, category));
                    }
                }
            }
            hits.extend(
                found
                    .into_iter()
                    .map(|(start, end, category)| {
                        (
                            origin.get(start).copied().unwrap_or(0),
                            origin.get(end).copied().unwrap_or(0),
                            category,
                        )
                    })
                    .filter(|&(start, end, _)| !skip(start, end)),
            );
        }
        merge_hits(hits)
    }

    fn plain_hits(&mut self, text: &str) -> Vec<Hit> {
        if self.exceeded || text.is_empty() {
            return Vec::new();
        }
        let mut longest = Vec::new();
        self.terms.matches(text, &mut longest);
        if !self.patterns.is_empty() {
            let cost = self
                .patterns
                .iter()
                .flatten()
                .map(|atom| match atom {
                    Atom::Class(ranges) => ranges.len(),
                    _ => 1,
                })
                .sum::<usize>()
                .saturating_mul(text.len());
            let Some(remaining) = self.steps.checked_sub(cost) else {
                self.exceeded = true;
                return Vec::new();
            };
            self.steps = remaining;
            for pattern in &self.patterns {
                glob_matches(pattern, text, &mut longest);
            }
        }
        let pii = matches!(
            self.options.profile,
            RedactProfile::Pii | RedactProfile::All
        );
        let secrets = self.scrubs_secrets();
        let text_has_aws_context = secrets && has_doc_aws_context(text);
        if text_has_aws_context {
            self.saw_aws_secret_context = true;
        }
        let mut hits = Vec::new();
        let mut consumed = 0;
        for (start, ch) in text.char_indices() {
            if start < consumed {
                continue;
            }
            let custom = longest.get(start).copied().unwrap_or_default();
            let mut best = (
                custom >> 1,
                if custom & 1 == 0 {
                    Category::Term
                } else {
                    Category::Pattern
                },
            );
            let Some((prefix, tail)) = text.split_at_checked(start) else {
                continue;
            };
            let prev = prefix.chars().next_back().unwrap_or(' ');
            if (secrets || pii) && !word(prev) {
                // A URI user and password go before the e-mail rule, so that
                // `scheme://user:pass@host` is one secret and not an e-mail.
                best = best_match(best, uri_credentials(tail, prefix), start, Category::Secret);
            }
            if secrets && !word(prev) {
                best = best_match(
                    best,
                    secret(tail, prefix, self.saw_aws_secret_context),
                    start,
                    Category::Secret,
                );
            }
            if pii && ch.is_ascii() {
                if !word(prev)
                    && (!prev.is_ascii() || !email_local(prev as u8))
                    && email_local(ch as u8)
                {
                    best = best_match(best, email(tail), start, Category::Email);
                }
                if !word(prev) {
                    best = pii_matches(tail, prefix, prev, best);
                }
            }
            if best.0 > start {
                consumed = best.0;
                hits.push((start, consumed, best.1));
            }
        }
        hits
    }

    fn replacement(&mut self, category: Category) -> &str {
        if let Some(slot) = self.counts.get_mut(category as usize) {
            *slot += 1;
        }
        if let Some(replacement) = &self.options.replacement {
            replacement
        } else if self.options.typed_placeholders {
            category.placeholder()
        } else {
            "[REDACTED]"
        }
    }

    fn text(&mut self, text: &mut Text) {
        let hits = self.hits(text);
        self.replace_hits(text, hits);
    }

    fn replace_hits(&mut self, text: &mut Text, hits: Vec<Hit>) {
        if hits.is_empty() {
            return;
        }
        let mut out = String::new();
        let mut last = 0;
        for (start, end, category) in hits {
            out.push_str(str_range(text, last, start));
            self.remember_slug(str_range(text, start, end), category);
            out.push_str(self.replacement(category));
            last = end;
        }
        out.push_str(str_from(text, last));
        *text = out.into_text();
    }

    fn remember_slug(&mut self, matched: &str, category: Category) {
        if matched.trim().len() >= 3 {
            self.redacted_tokens.insert(matched.to_owned());
        }
        if !matches!(category, Category::Term | Category::Pattern) || self.options.case_insensitive
        {
            let label = [Inline::Str(
                weavon_ast::join_text!("x ", matched).into_text(),
            )];
            for slug in [
                auto_identifier(&label, Default::default()),
                commonmark_auto_identifier(&label, Default::default()),
            ] {
                if let Some(token) = slug.strip_prefix("x-").filter(|token| !token.is_empty()) {
                    self.pii_slug_tokens
                        .insert(weavon_ast::join_text!("-", token, "-"));
                }
            }
        } else if matched.chars().any(char::is_whitespace) {
            let hyphenated = matched.split_whitespace().collect::<Vec<_>>().join("-");
            if !hyphenated.is_empty() {
                self.term_slug_tokens
                    .insert(weavon_ast::join_text!("-", hyphenated, "-"));
            }
        }
    }

    pub(super) fn anchors(
        &mut self,
        doc: &mut Pandoc,
        original: &HashMap<Text, Text>,
        ids: &mut IdentifierSet,
    ) {
        let pii_slugs = Terms::new(
            &std::mem::take(&mut self.pii_slug_tokens)
                .into_iter()
                .collect::<Vec<_>>(),
            true,
        );
        let term_slugs = Terms::new(
            &std::mem::take(&mut self.term_slug_tokens)
                .into_iter()
                .collect::<Vec<_>>(),
            false,
        );
        let has_sensitive_slug = |id: &str| {
            let wrapped = weavon_ast::join_text!("-", id, "-");
            let mut matches = Vec::new();
            pii_slugs.matches(&wrapped, &mut matches);
            if !matches.is_empty() {
                return true;
            }
            term_slugs.matches(&wrapped, &mut matches);
            !matches.is_empty()
        };
        let mut renamed = HashMap::new();
        visit_anchors(doc, |attr, label, _| {
            let old = attr.id.clone();
            let changed = original
                .get(&old)
                .is_some_and(|text| *text != stringify(label));
            if changed {
                attr.id = auto_identifier(label, Default::default());
            } else {
                self.text(&mut attr.id);
                if attr.id != old {
                    attr.id = auto_identifier(&[Inline::Str(attr.id.clone())], Default::default());
                }
            }
            if has_sensitive_slug(&attr.id) {
                attr.id = text_from("redacted");
            }
            if attr.id != old {
                attr.id = ids.unique(&attr.id);
                renamed.entry(old).or_insert_with(|| attr.id.clone());
            }
        });
        let mut fragment = |fragment: &str| {
            let decoded = crate::util::percent_decode(fragment);
            if let Some(id) = renamed.get(decoded.as_str()) {
                return Some(id.clone());
            }
            if has_sensitive_slug(&decoded) {
                return Some(text_from("redacted"));
            }
            let mut id: Text = text_from(decoded.as_str());
            self.text(&mut id);
            (id != decoded).then_some(id)
        };
        walk::walk_inlines_mut(doc, |inline| match inline {
            Inline::Link(link) => {
                if let Some(id) = link.2.url.strip_prefix('#').and_then(&mut fragment) {
                    link.2.url = weavon_ast::join_text!("#", id).into_text();
                }
            }
            Inline::RawInline(raw) if raw.0.0 == FormatId::Html => {
                rewrite_raw_fragments(&mut raw.1, &mut fragment);
            }
            _ => {}
        });
        walk::walk_blocks_mut(doc, |block| {
            if let Block::RawBlock(raw) = block
                && raw.0.0 == FormatId::Html
            {
                rewrite_raw_fragments(&mut raw.1, &mut fragment);
            }
        });
    }

    pub(super) fn metadata(&mut self, map: &mut BTreeMap<Text, MetaValue>) {
        let all = self.scrubs_metadata();
        let mut keep = BTreeMap::new();
        for (key, mut value) in std::mem::take(map) {
            let known = METADATA.split(' ').find(|k| key.eq_ignore_ascii_case(k));
            if all {
                self.report.metadata_keys.push(known.unwrap_or("[custom]"));
                let text = crate::shared::stringify_meta(&value);
                let trimmed = text.trim();
                if trimmed.len() >= 3 {
                    self.removed_metadata_values.insert(trimmed.to_owned());
                }
            } else {
                if self.scrubs_secrets() && credential_key(&key) {
                    self.credential_value(&mut value);
                } else {
                    self.meta_value(&mut value);
                }
                keep.insert(key, value);
            }
        }
        *map = keep;
    }

    fn scrubs_metadata(&self) -> bool {
        self.options.scrub_metadata
            || matches!(
                self.options.profile,
                RedactProfile::Metadata | RedactProfile::All
            )
    }

    pub(super) fn scrubs_secrets(&self) -> bool {
        matches!(
            self.options.profile,
            RedactProfile::Secrets | RedactProfile::All
        )
    }

    fn credential_value(&mut self, value: &mut MetaValue) {
        let raw = crate::shared::stringify_meta(value);
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            if trimmed.len() >= 3 {
                self.redacted_tokens.insert(trimmed.to_owned());
            }
            *value = MetaValue::MetaString(text_from(self.replacement(Category::Secret)));
        }
    }

    fn meta_value(&mut self, value: &mut MetaValue) {
        match value {
            MetaValue::MetaString(text) => self.text(text),
            MetaValue::MetaMap(map) => self.metadata(map),
            MetaValue::MetaList(list) => list.iter_mut().for_each(|v| self.meta_value(v)),
            MetaValue::MetaInlines(inlines) => {
                walk::walk_mut(inlines, self);
                self.scan_inlines(inlines);
            }
            MetaValue::MetaBlocks(blocks) => walk::walk_mut(blocks, self),
            MetaValue::MetaBool(_) => {}
        }
    }

    pub(super) fn media(&mut self, media: &mut MediaBag) {
        let original = std::mem::take(media);
        // Reserve existing names so that a new name cannot replace another image.
        let names = original
            .iter()
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>();
        let mut original = original;
        for (index, path) in names.iter().enumerate() {
            let Some(mut image) = original.remove(path) else {
                continue;
            };
            let bytes = &image.contents;
            let scrubber: Option<(&str, ImageScrubber)> = match image.mime_type.as_str() {
                "image/jpeg" | "image/jpg" | "image/pjpeg" => Some(("image/jpeg", strip_jpeg)),
                "image/png" => Some(("image/png", strip_png)),
                "image/gif" => Some(("image/gif", strip_gif)),
                _ if bytes.starts_with(b"\xff\xd8") => Some(("image/jpeg", strip_jpeg)),
                _ if bytes.starts_with(PNG_SIGNATURE) => Some(("image/png", strip_png)),
                _ if bytes.starts_with(b"GIF") => Some(("image/gif", strip_gif)),
                _ => {
                    let extension = path
                        .rsplit_once('.')
                        .map(|(_, ext)| ext.to_ascii_lowercase());
                    match extension.as_deref() {
                        Some("jpg" | "jpeg" | "jpe") => Some(("image/jpeg", strip_jpeg)),
                        Some("png") => Some(("image/png", strip_png)),
                        Some("gif") => Some(("image/gif", strip_gif)),
                        _ => None,
                    }
                }
            };
            if let Some((mime, scrub)) = scrubber {
                let Some(clean) = scrub(bytes) else {
                    self.removed_media.insert(path.clone());
                    self.report.skipped_images += 1;
                    continue;
                };
                image.mime_type = text_from(mime);
                if clean.len() != bytes.len() {
                    if mime == "image/jpeg" {
                        self.report.exif_images += 1;
                    } else {
                        self.report.other_scrubbed_images += 1;
                    }
                    image.contents = clean;
                }
            }
            let mut name = path.clone();
            self.text(&mut name);
            if name != *path {
                // A generated name preserves the file extension and cannot contain source text.
                let extension = weavon_ast::match_name! { image.mime_type.as_str(),
                    "image/jpeg" => ".jpg",
                    "image/png" => ".png",
                    "image/gif" => ".gif",
                    "image/svg+xml" => ".svg",
                    _ => "",
                };
                let mut suffix = index;
                loop {
                    name = weavon_ast::join_text!("redacted-media/", suffix, "", extension)
                        .into_text();
                    if original.get(&name).is_none() && media.get(&name).is_none() {
                        break;
                    }
                    suffix += 1;
                }
                self.renamed.insert(path.clone(), name.clone());
            } else {
                // Keep image targets intact even if a rule would match binary data in a URI.
                self.renamed.insert(path.clone(), path.clone());
            }
            media.insert(name, image);
        }
    }

    fn attr(&mut self, attr: &mut Attr) {
        for class in &mut attr.classes {
            self.text(class);
        }
        if self.scrubs_metadata() {
            attr.attributes.retain(|(key, _)| {
                !METADATA
                    .split(' ')
                    .any(|known| key.eq_ignore_ascii_case(known))
            });
        }
        for (key, value) in &mut attr.attributes {
            self.text(key);
            self.text(value);
        }
    }

    fn raw(&mut self, text: &mut Text) {
        let mut rest = text.as_str();
        if rest.contains("<!--") {
            let mut kept = String::new();
            while let Some((prefix, after)) = rest.split_once("<!--") {
                kept.push_str(prefix);
                self.report.comments += 1;
                rest = after.split_once("-->").map_or("", |(_, tail)| tail);
            }
            kept.push_str(rest);
            *text = kept.into_text();
        }
        // `anchors` rewrites each `#fragment` of a raw link, so the decoded
        // text of a fragment such as `#alice%40example.com` stays for it.
        let fragments = raw_fragments(text);
        let hits = self.hits_except(text, |start, end| {
            fragments
                .iter()
                .any(|&(first, last)| first <= start && end <= last)
        });
        self.replace_hits(text, hits);
    }

    fn scan_inlines(&mut self, inlines: &mut Vec<Inline>) {
        let mut run = Vec::new();
        let mut cite_touched = Vec::new();
        let mut matched_texts = Vec::new();
        let mut did_redact = false;
        self.inline_runs(
            inlines,
            &mut run,
            None,
            &mut cite_touched,
            &mut matched_texts,
            &mut did_redact,
        );
        if self.inline_run(&mut run, &mut cite_touched, &mut matched_texts) {
            did_redact = true;
        }
        drop(run);
        if did_redact {
            let mut cite_cursor = 0;
            cleanup_after_inline_redaction(
                inlines,
                &cite_touched,
                &matched_texts,
                &mut cite_cursor,
            );
        }
    }

    fn inline_runs<'a>(
        &mut self,
        inlines: &'a mut [Inline],
        run: &mut Vec<(&'a mut Inline, Option<usize>)>,
        cite_idx: Option<usize>,
        cite_touched: &mut Vec<bool>,
        matched_texts: &mut Vec<String>,
        did_redact: &mut bool,
    ) {
        for node in inlines {
            match node {
                Inline::Emph(children)
                | Inline::Strong(children)
                | Inline::Underline(children)
                | Inline::SmallCaps(children)
                | Inline::Strikeout(children)
                | Inline::Subscript(children)
                | Inline::Superscript(children) => self.inline_runs(
                    children,
                    run,
                    cite_idx,
                    cite_touched,
                    matched_texts,
                    did_redact,
                ),
                Inline::Span(span) => self.inline_runs(
                    &mut span.1,
                    run,
                    cite_idx,
                    cite_touched,
                    matched_texts,
                    did_redact,
                ),
                Inline::Link(link) => self.inline_runs(
                    &mut link.1,
                    run,
                    cite_idx,
                    cite_touched,
                    matched_texts,
                    did_redact,
                ),
                Inline::Cite(cite) => {
                    let idx = cite_touched.len();
                    cite_touched.push(false);
                    self.inline_runs(
                        &mut cite.1,
                        run,
                        Some(idx),
                        cite_touched,
                        matched_texts,
                        did_redact,
                    );
                }
                node @ (Inline::Str(_) | Inline::Space | Inline::SoftBreak | Inline::LineBreak) => {
                    run.push((node, cite_idx))
                }
                node => {
                    if self.inline_run(run, cite_touched, matched_texts) {
                        *did_redact = true;
                    }
                    run.clear();
                    if let Inline::Quoted(_, children) = node {
                        self.scan_inlines(children);
                    }
                }
            }
        }
    }

    fn inline_run(
        &mut self,
        run: &mut [(&mut Inline, Option<usize>)],
        cite_touched: &mut [bool],
        matched_texts: &mut Vec<String>,
    ) -> bool {
        if let [(node, cite_idx)] = run
            && let Inline::Str(text) = node
        {
            let hits = self.hits(text);
            if hits.is_empty() {
                return false;
            }
            for &(start, end, _) in &hits {
                matched_texts.push(str_range(text, start, end).to_owned());
            }
            if let Some(idx) = *cite_idx
                && let Some(flag) = cite_touched.get_mut(idx)
            {
                *flag = true;
            }
            self.replace_hits(text, hits);
            return true;
        }
        let mut text = String::new();
        for (node, _) in run.iter() {
            match **node {
                Inline::Str(ref s) => text.push_str(s),
                Inline::Space | Inline::SoftBreak => text.push(' '),
                _ => text.push('\n'),
            }
        }
        let hits = self.hits(&text);
        if hits.is_empty() {
            return false;
        }
        for &(start, end, _) in &hits {
            matched_texts.push(str_range(&text, start, end).to_owned());
        }
        let mut hits = hits.into_iter().peekable();
        let mut offset = 0;
        let mut covered = 0;
        for (node, cite_idx) in run {
            let length = match node {
                Inline::Str(s) => s.len(),
                _ => 1,
            };
            let end = offset + length;
            if covered > offset || hits.peek().is_some_and(|hit| hit.0 < end) {
                if let Some(idx) = *cite_idx
                    && let Some(flag) = cite_touched.get_mut(idx)
                {
                    *flag = true;
                }
                let mut out = String::new();
                let mut cursor = covered.max(offset);
                while let Some((start, stop, category)) = hits.next_if(|hit| hit.0 < end) {
                    out.push_str(str_range(&text, cursor, start));
                    self.remember_slug(str_range(&text, start, stop), category);
                    out.push_str(self.replacement(category));
                    cursor = stop;
                }
                if cursor < end {
                    out.push_str(str_range(&text, cursor, end));
                }
                covered = cursor;
                **node = Inline::Str(out.into_text());
            }
            offset = end;
        }
        true
    }
}
impl VisitorMut for Scrubber<'_> {
    fn inline(&mut self, inline: &mut Inline) {
        match inline {
            Inline::Code(b) => {
                self.attr(&mut b.0);
                self.text(&mut b.1);
            }
            Inline::Span(b) if !collaboration(&b.0) => self.attr(&mut b.0),
            Inline::RawInline(b) => self.raw(&mut b.1),
            Inline::Math(_, text) => self.text(text),
            Inline::Link(b) => {
                self.attr(&mut b.0);
                if !b.2.url.starts_with('#') {
                    self.text(&mut b.2.url);
                }
                self.text(&mut b.2.title);
            }
            Inline::Image(b) => {
                self.attr(&mut b.0);
                let removed = self.removed_media.contains(&b.2.url);
                if let Some(name) = self.renamed.get(&b.2.url) {
                    b.2.url = name.clone();
                } else {
                    self.text(&mut b.2.url);
                }
                self.text(&mut b.2.title);
                self.scan_inlines(&mut b.1);
                if removed {
                    *inline = Inline::span(std::mem::take(&mut b.0), std::mem::take(&mut b.1));
                }
            }
            Inline::Cite(b) => {
                for cite in &mut b.0 {
                    self.text(&mut cite.id);
                    self.scan_inlines(&mut cite.prefix);
                    self.scan_inlines(&mut cite.suffix);
                }
            }
            _ => {}
        }
    }

    fn inlines(&mut self, inlines: &mut Vec<Inline>) {
        if !inlines.iter().any(|node| match node {
            Inline::Span(b) => collaboration(&b.0),
            Inline::RawInline(b) => b.1.is_empty(),
            _ => false,
        }) {
            return;
        }
        for inline in std::mem::take(inlines) {
            match inline {
                Inline::Span(b) if collaboration(&b.0) => {
                    self.report.comments += 1;
                    if b.0.has_class("insertion") {
                        inlines.extend(b.1);
                    }
                }
                Inline::RawInline(b) if b.1.is_empty() => {}
                inline => inlines.push(inline),
            }
        }
    }

    fn block(&mut self, block: &mut Block) {
        match block {
            Block::Para(inlines) | Block::Plain(inlines) => self.scan_inlines(inlines),
            Block::LineBlock(lines) => lines.iter_mut().for_each(|line| self.scan_inlines(line)),
            Block::DefinitionList(items) => items
                .iter_mut()
                .for_each(|(term, _)| self.scan_inlines(term)),
            Block::CodeBlock(b) => {
                self.attr(&mut b.0);
                self.text(&mut b.1);
            }
            Block::RawBlock(b) => self.raw(&mut b.1),
            Block::Header(b) => {
                self.attr(&mut b.1);
                self.scan_inlines(&mut b.2);
            }
            Block::Figure(b) => {
                self.attr(&mut b.0);
                if let Some(short) = &mut b.1.short {
                    self.scan_inlines(short);
                }
            }
            Block::Div(b) if !collaboration(&b.0) => self.attr(&mut b.0),
            Block::Table(table) => {
                self.attr(&mut table.attr);
                if let Some(short) = &mut table.caption.short {
                    self.scan_inlines(short);
                }
                self.attr(&mut table.head.attr);
                self.attr(&mut table.foot.attr);
                for body in &mut table.bodies {
                    self.attr(&mut body.attr);
                }
                for row in table_rows(table) {
                    self.attr(&mut row.attr);
                    for cell in &mut row.cells {
                        self.attr(&mut cell.attr);
                    }
                }
            }
            _ => {}
        }
    }

    fn blocks(&mut self, blocks: &mut Vec<Block>) {
        let mut kept = Vec::with_capacity(blocks.len());
        for block in std::mem::take(blocks) {
            match block {
                Block::Div(b) if collaboration(&b.0) => {
                    self.report.comments += 1;
                    if b.0.has_class("insertion") {
                        kept.extend(b.1);
                    }
                }
                Block::RawBlock(b) if b.1.is_empty() => {}
                block => kept.push(block),
            }
        }
        *blocks = kept;
    }
}
