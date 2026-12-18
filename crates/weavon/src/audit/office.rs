//! The losses of the DOCX, PPTX and ODT readers.
//!
//! The scan reads the start tags of each part in one pass. It does not
//! parse the XML, so it is fast, and a broken part gives no event.

use weavon_core::{Context, ReaderOptions, Result};

use super::LossEvent;

#[cfg(feature = "format-office")]
pub(super) fn scan(
    bytes: &[u8],
    format: &str,
    reader_options: &ReaderOptions,
    context: &Context,
) -> Result<Vec<LossEvent>> {
    use weavon_archive::zip::{Archive, ArchiveLimits};
    use weavon_core::FormatId;

    let Ok(mut archive) = Archive::open(bytes, ArchiveLimits::from_limits(&context.limits)) else {
        return Ok(Vec::new());
    };
    let names: Vec<String> = archive
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let mut part = |name: &str| -> Option<String> {
        let bytes = archive.read(name).ok()??;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    };
    let check = || context.check_deadline();
    match FormatId::from_name(format) {
        Some(FormatId::Docx) => rules::docx(&mut part, reader_options, &check),
        Some(FormatId::Pptx) => rules::pptx(&mut part, &names, &check),
        Some(FormatId::Odt) => rules::odt(&mut part, &check),
        _ => Ok(Vec::new()),
    }
}

#[cfg(not(feature = "format-office"))]
pub(super) fn scan(_: &[u8], _: &str, _: &ReaderOptions, _: &Context) -> Result<Vec<LossEvent>> {
    Ok(Vec::new())
}

/// The rules of each package format. They take the text of a part by name
/// and a check of the conversion deadline.
#[cfg(any(feature = "format-office", all(test, feature = "format-markdown")))]
pub(super) mod rules {
    use std::collections::{HashMap, HashSet};
    use weavon_ast::SortCold as _;

    use weavon_core::{Extension, ReaderOptions, Result, TrackChanges};

    use crate::audit::{LossCategory, LossEvent, LossOrigin, LossSeverity};

    /// Checks the conversion deadline.
    pub(crate) type Check<'a> = &'a dyn Fn() -> Result<()>;

    /// The scan checks the deadline after this number of tags.
    const TAGS_PER_CHECK: usize = 4096;

    fn event(
        code: &str,
        severity: LossSeverity,
        category: LossCategory,
        part: &str,
        count: usize,
        message: String,
    ) -> LossEvent {
        LossEvent::new(code, severity, category, LossOrigin::Reader, message)
            .with_subject(part.to_owned())
            .with_count(u32::try_from(count).unwrap_or(u32::MAX))
    }

    /// Returns the index of the first `needle` at or after `from`, else the
    /// end of `text`.
    fn find_from(text: &str, from: usize, needle: &str) -> usize {
        text.get(from..)
            .and_then(|rest| rest.find(needle))
            .map_or(text.len(), |at| from + at)
    }

    /// Returns the index of the `>` that ends the tag that starts before
    /// `from`, else the end of `xml`. A `>` in a quoted attribute value
    /// does not end the tag.
    fn tag_end(xml: &[u8], from: usize) -> usize {
        let mut quote = None;
        let rest = xml.get(from..).unwrap_or_default();
        for (offset, &byte) in rest.iter().enumerate() {
            match (quote, byte) {
                (None, b'>') => return from + offset,
                (None, b'"' | b'\'') => quote = Some(byte),
                (Some(open), _) if byte == open => quote = None,
                _ => {}
            }
        }
        xml.len()
    }

    /// Calls `visit` with the name and the attribute text of each start
    /// tag of `xml`, in one pass from the start to the end.
    ///
    /// The pass skips comments, CDATA sections, processing instructions,
    /// declarations and end tags. It also skips the content of each
    /// `mc:Fallback` element: the fallback is a second form of the content
    /// of the `mc:Choice` before it, for example a VML text box beside a
    /// DrawingML text box.
    pub(crate) fn for_each_start_tag<'a>(
        xml: &'a str,
        check: Check<'_>,
        mut visit: impl FnMut(&'a str, &'a str),
    ) -> Result<()> {
        let bytes = xml.as_bytes();
        let mut at = 0;
        let mut fallback_depth = 0usize;
        let mut tags = 0usize;
        check()?;
        while let Some(offset) = xml.get(at..).and_then(|rest| rest.find('<')) {
            tags += 1;
            if tags.is_multiple_of(TAGS_PER_CHECK) {
                check()?;
            }
            let start = at + offset;
            let rest = xml.get(start..).unwrap_or("");
            if rest.starts_with("<!--") {
                at = find_from(xml, start + 4, "-->") + 3;
                continue;
            }
            if rest.starts_with("<![CDATA[") {
                at = find_from(xml, start + 9, "]]>") + 3;
                continue;
            }
            if rest.starts_with("<?") {
                at = find_from(xml, start + 2, "?>") + 2;
                continue;
            }
            let end = tag_end(bytes, start + 1);
            at = end + 1;
            let inner = xml.get(start + 1..end.min(xml.len())).unwrap_or("");
            if inner.starts_with('!') {
                continue;
            }
            if let Some(name) = inner.strip_prefix('/') {
                if name.trim_end() == "mc:Fallback" {
                    fallback_depth = fallback_depth.saturating_sub(1);
                }
                continue;
            }
            let name_end = inner
                .find(|c: char| c.is_ascii_whitespace() || c == '/')
                .unwrap_or(inner.len());
            let (name, attrs_tail) = inner.split_at_checked(name_end).unwrap_or((inner, ""));
            if name == "mc:Fallback" {
                if !inner.ends_with('/') {
                    fallback_depth += 1;
                }
                continue;
            }
            if fallback_depth == 0 && !name.is_empty() {
                visit(name, attrs_tail);
            }
        }
        check()?;
        Ok(())
    }

    /// Returns the value of the attribute `key` in the attribute text of a
    /// start tag.
    fn attribute<'a>(attributes: &'a str, key: &str) -> Option<&'a str> {
        let mut rest = attributes;
        loop {
            rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
            let name_end = rest.find(|c: char| c == '=' || c.is_ascii_whitespace())?;
            let (name, after_name) = rest.split_at_checked(name_end)?;
            rest = after_name.trim_start().strip_prefix('=')?.trim_start();
            let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let (value, tail) = rest.get(1..)?.split_once(quote)?;
            if name == key {
                return Some(value);
            }
            rest = tail;
        }
    }

    /// The number of start tags of each element name in one part.
    #[derive(Default)]
    pub(crate) struct Counts<'a>(HashMap<&'a str, usize>);

    impl<'a> Counts<'a> {
        fn add(&mut self, name: &'a str) {
            *self.0.entry(name).or_default() += 1;
        }

        pub(crate) fn get(&self, name: &str) -> usize {
            self.0.get(name).copied().unwrap_or(0)
        }

        fn sum(&self, names: &[&str]) -> usize {
            names.iter().map(|name| self.get(name)).sum()
        }
    }

    /// Returns the number of start tags of each element name in `xml`.
    pub(crate) fn count_elements<'a>(xml: &'a str, check: Check<'_>) -> Result<Counts<'a>> {
        let mut counts = Counts::default();
        for_each_start_tag(xml, check, |name, _| counts.add(name))?;
        Ok(counts)
    }

    /// Returns the identifiers of the styles with `w:customStyle="1"`.
    fn custom_styles(styles: &str, check: Check<'_>) -> Result<HashSet<String>> {
        let mut ids = HashSet::new();
        for_each_start_tag(styles, check, |name, attributes| {
            if name != "w:style"
                || !matches!(
                    attribute(attributes, "w:customStyle"),
                    Some("1" | "true" | "on")
                )
            {
                return;
            }
            if let Some(id) = attribute(attributes, "w:styleId") {
                ids.insert(id.to_owned());
            }
        })?;
        Ok(ids)
    }

    /// The drawing elements of a part that the readers drop or flatten.
    fn drawings(counts: &Counts<'_>, part: &str, events: &mut Vec<LossEvent>) {
        // Each text box has one content element: `w:txbxContent` in the
        // `wps:txbx` of a DrawingML shape or in the `v:textbox` of a VML
        // shape.
        let text_boxes = counts.sum(&["w:txbxContent", "draw:text-box"]);
        if text_boxes > 0 {
            events.push(event(
                "office-text-box-flattened",
                LossSeverity::Flattened,
                LossCategory::OfficeElement,
                part,
                text_boxes,
                weavon_ast::join_text!(
                    text_boxes,
                    " text box(es) in ",
                    part,
                    ": the text stays, but the box, its position and its frame go"
                ),
            ));
        }
        let smart_art = counts.get("dgm:relIds");
        if smart_art > 0 {
            events.push(event(
                "office-smartart-dropped",
                LossSeverity::Dropped,
                LossCategory::OfficeElement,
                part,
                smart_art,
                weavon_ast::join_text!(
                    smart_art,
                    " SmartArt diagram(s) in ",
                    part,
                    " are not in the output"
                ),
            ));
        }
        let charts = counts.get("c:chart");
        if charts > 0 {
            events.push(event(
                "office-chart-dropped",
                LossSeverity::Dropped,
                LossCategory::OfficeElement,
                part,
                charts,
                weavon_ast::join_text!(charts, " chart(s) in ", part, " are not in the output"),
            ));
        }
        // A shape with a text box is a text box. The other shapes, the
        // VML shapes that are not images and the custom shapes go.
        let shapes = counts.get("wps:wsp").saturating_sub(counts.get("wps:txbx"))
            + counts.sum(&["v:rect", "v:oval", "v:line", "draw:custom-shape", "p:cxnSp"]);
        if shapes > 0 {
            events.push(event(
                "office-shape-dropped",
                LossSeverity::Dropped,
                LossCategory::OfficeElement,
                part,
                shapes,
                weavon_ast::join_text!(
                    shapes,
                    " drawing shape(s) in ",
                    part,
                    " are not in the output"
                ),
            ));
        }
    }

    pub(crate) fn docx(
        part: &mut dyn FnMut(&str) -> Option<String>,
        options: &ReaderOptions,
        check: Check<'_>,
    ) -> Result<Vec<LossEvent>> {
        let mut events = Vec::new();
        let document_part = "word/document.xml";
        let Some(document) = part(document_part) else {
            return Ok(events);
        };
        let mut counts = Counts::default();
        let mut used_styles: Vec<&str> = Vec::new();
        for_each_start_tag(&document, check, |name, attributes| {
            counts.add(name);
            if matches!(name, "w:pStyle" | "w:rStyle")
                && let Some(id) = attribute(attributes, "w:val")
                && !used_styles.contains(&id)
            {
                used_styles.push(id);
            }
        })?;
        drawings(&counts, document_part, &mut events);
        if options.track_changes != TrackChanges::AllChanges {
            let changes = counts.sum(&["w:ins", "w:del", "w:moveFrom", "w:moveTo"]);
            if changes > 0 {
                let kept = if options.track_changes == TrackChanges::RejectChanges {
                    "the old text"
                } else {
                    "the new text"
                };
                events.push(event(
                    "office-tracked-change-dropped",
                    LossSeverity::Dropped,
                    LossCategory::TrackedChange,
                    document_part,
                    changes,
                    weavon_ast::join_text!(
                        changes,
                        " tracked change(s): the output keeps only ",
                        kept,
                        ", without the authors and dates (use --track-changes=all to keep them)"
                    ),
                ));
            }
            let comments_part = "word/comments.xml";
            let comments = match part(comments_part) {
                Some(xml) => count_elements(&xml, check)?.get("w:comment"),
                None => 0,
            };
            if comments > 0 {
                events.push(event(
                    "office-comment-dropped",
                    LossSeverity::Dropped,
                    LossCategory::Comment,
                    comments_part,
                    comments,
                    weavon_ast::join_text!(
                        comments,
                        " comment(s) are not in the output (use --track-changes=all to keep them)"
                    ),
                ));
            }
        }
        if !options.extensions.contains(Extension::Styles)
            && let Some(styles) = part("word/styles.xml")
        {
            let custom = custom_styles(&styles, check)?;
            let mut used: Vec<&str> = used_styles
                .into_iter()
                .filter(|id| custom.contains(*id))
                .collect();
            used.sort_cold();
            if !used.is_empty() {
                events.push(event(
                    "office-custom-style-flattened",
                    LossSeverity::Flattened,
                    LossCategory::Style,
                    "word/styles.xml",
                    used.len(),
                    weavon_ast::join_text!(
                        used.len(),
                        " custom style(s) go: ",
                        used.join(", "),
                        " (use -f docx+styles to keep them as custom-style attributes)"
                    ),
                ));
            }
        }
        Ok(events)
    }

    pub(crate) fn pptx(
        part: &mut dyn FnMut(&str) -> Option<String>,
        names: &[String],
        check: Check<'_>,
    ) -> Result<Vec<LossEvent>> {
        let mut events = Vec::new();
        let mut comments = 0;
        for name in names {
            let slide = name.starts_with("ppt/slides/slide") && name.ends_with(".xml");
            let comment = name.starts_with("ppt/comments/") && name.ends_with(".xml");
            if !slide && !comment {
                continue;
            }
            let Some(xml) = part(name) else {
                continue;
            };
            let counts = count_elements(&xml, check)?;
            if slide {
                drawings(&counts, name, &mut events);
            } else {
                comments += counts.get("p:cm");
            }
        }
        if comments > 0 {
            events.push(event(
                "office-comment-dropped",
                LossSeverity::Dropped,
                LossCategory::Comment,
                "ppt/comments",
                comments,
                weavon_ast::join_text!(comments, " slide comment(s) are not in the output"),
            ));
        }
        Ok(events)
    }

    pub(crate) fn odt(
        part: &mut dyn FnMut(&str) -> Option<String>,
        check: Check<'_>,
    ) -> Result<Vec<LossEvent>> {
        let mut events = Vec::new();
        let content_part = "content.xml";
        let Some(content) = part(content_part) else {
            return Ok(events);
        };
        let counts = count_elements(&content, check)?;
        drawings(&counts, content_part, &mut events);
        let comments = counts.get("office:annotation");
        if comments > 0 {
            events.push(event(
                "office-comment-dropped",
                LossSeverity::Dropped,
                LossCategory::Comment,
                content_part,
                comments,
                weavon_ast::join_text!(comments, " comment(s) are not in the output"),
            ));
        }
        let changes = counts.get("text:changed-region");
        if changes > 0 {
            events.push(event(
                "office-tracked-change-dropped",
                LossSeverity::Dropped,
                LossCategory::TrackedChange,
                content_part,
                changes,
                weavon_ast::join_text!(changes, " tracked change(s) are not in the output"),
            ));
        }
        Ok(events)
    }
}
