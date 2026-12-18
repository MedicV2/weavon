use crate::CrateResult as Result;
use weavon_archive::mathml::mathml_to_tex;
use weavon_archive::media::{base64_decode, image_size_and_mime, is_safe_media_path};
use weavon_archive::xml::{self, XmlBudget, XmlElement, XmlNode, XmlOptions};
use weavon_ast::{Attr, Citation, CitationMode, Inline, MathType, Target};
use weavon_core::shared::{auto_identifier, percent_decode, stringify, text_owned};
use weavon_core::{CompatMode, Error, Extensions, MediaItem};

use super::Converter;
use crate::ns::{DRAW, MATH, OFFICE, SVG, TEXT, XLINK, is_el};
use crate::reader::styles::{TextProps, VerticalPos};

enum FrameFormula {
    Formula(String),
    Omit,
    Fallback,
}

impl FrameFormula {
    fn decode(math: &XmlElement, max_depth: usize) -> Self {
        mathml_to_tex(math, max_depth).map_or(Self::Omit, Self::Formula)
    }
}

impl<'a, 'b> Converter<'a, 'b> {
    pub(super) fn convert_inlines(
        &mut self,
        parent: &XmlElement,
        depth: usize,
    ) -> Result<Vec<Inline>> {
        Ok(normalize_inlines(self.convert_inlines_raw(parent, depth)?))
    }

    pub(super) fn convert_inline_node(
        &mut self,
        node: &XmlNode,
        depth: usize,
        out: &mut Vec<Inline>,
    ) -> Result<()> {
        match node {
            XmlNode::Text(text) => {
                self.charge_repeated_bytes(text.len().saturating_mul(4))?;
                push_prose_text(text, out);
            }
            XmlNode::Element(el) => {
                self.convert_inline_element(el, depth, out)?;
            }
        }
        Ok(())
    }

    pub(super) fn convert_inline_element(
        &mut self,
        el: &XmlElement,
        depth: usize,
        out: &mut Vec<Inline>,
    ) -> Result<()> {
        self.check_depth(depth)?;
        self.charge_repeated_element(el)?;

        if is_el(el, TEXT, "span") {
            let style_name = el.attr(TEXT, "style-name");
            if style_name.is_some_and(|sn| self.styles.is_inline_code(sn)) {
                let inlines = self.convert_inlines(el, depth + 1)?;
                out.push(Inline::code(Attr::default(), stringify(&inlines)));
                return Ok(());
            }
            let props = style_name
                .map(|sn| self.styles.direct_text_props(sn))
                .unwrap_or_default();
            let custom_style = if self
                .options
                .extensions
                .contains(weavon_core::Extension::Styles)
            {
                style_name.and_then(|sn| self.styles.custom_style_name(sn, self.max_depth))
            } else {
                None
            };
            let language = style_name
                .filter(|_| self.context.compat_mode().is_native())
                .and_then(|name| self.styles.latin_language(name, self.max_depth))
                .filter(|_| has_only_latin_text(el))
                .map(weavon_core::shared::text_from);
            if has_any_text_prop(props) || custom_style.is_some() || language.is_some() {
                let inner = self.convert_inlines(el, depth + 1)?;
                let styled = if has_any_text_prop(props) {
                    apply_text_props(inner, props)
                } else {
                    inner
                };
                let mut attr = Attr::default();
                if let Some(custom) = custom_style {
                    attr.attributes
                        .push(("custom-style".into(), text_owned(custom)));
                }
                if let Some(lang) = language {
                    attr.attributes.push(("lang".into(), lang));
                }
                if attr.attributes.is_empty() {
                    out.extend(styled);
                } else {
                    out.push(Inline::span(attr, styled));
                }
            } else {
                self.convert_inline_children(el, depth + 1, out)?;
            }
        } else if is_el(el, TEXT, "ruby") {
            self.convert_ruby(el, depth + 1, out)?;
        } else if is_el(el, TEXT, "s") {
            let count = space_count(el);
            self.charge_spaces(count)?;
            // Pandoc joins the first space with a space or a break before it.
            if count > 0 {
                let joined = match out.last() {
                    Some(Inline::Space) => {
                        out.pop();
                        0
                    }
                    Some(Inline::SoftBreak | Inline::LineBreak) => 1,
                    _ => 0,
                };
                out.extend(std::iter::repeat_n(Inline::Space, count - joined));
            }
        } else if is_el(el, TEXT, "tab") {
            // Multiple consecutive tabs/spaces collapse to one Space (verified in `tab.native`).
            if !matches!(
                out.last(),
                Some(Inline::Space | Inline::SoftBreak | Inline::LineBreak)
            ) {
                out.push(Inline::Space);
            }
        } else if is_el(el, TEXT, "line-break") {
            // A line break takes the place of a space or a soft break next to it.
            if matches!(out.last(), Some(Inline::Space | Inline::SoftBreak)) {
                out.pop();
            }
            out.push(Inline::LineBreak);
        } else if is_el(el, TEXT, "soft-page-break") {
            // Transparent; does not split Str tokens.
        } else if is_el(el, TEXT, "a") {
            let href = el.attr(XLINK, "href").unwrap_or("");
            let url = self.hyperlink_url(href);
            let title = weavon_ast::Text::new(el.attr(OFFICE, "title").unwrap_or(""));
            let inner = normalize_inlines(self.convert_inlines_raw(el, depth + 1)?);
            out.push(Inline::link(Attr::default(), inner, Target { url, title }));
        } else if is_el(el, TEXT, "bookmark") || is_el(el, TEXT, "bookmark-start") {
            if let Some(name) = el.attr(TEXT, "name")
                && let Some(id) = self.bookmark_ids.get(name)
            {
                out.push(Inline::span(
                    Attr::new(id.clone(), Vec::new(), Vec::new()),
                    Vec::new(),
                ));
            }
        } else if is_el(el, TEXT, "bookmark-end") || is_el(el, TEXT, "reference-mark-end") {
            // End markers emit nothing.
        } else if is_el(el, TEXT, "bookmark-ref") {
            let inner = normalize_inlines(self.convert_inlines_raw(el, depth + 1)?);
            if let Some(ref_name) = el.attr(TEXT, "ref-name")
                && let Some(id) = self.bookmark_ids.get(ref_name)
            {
                out.push(Inline::link(
                    Attr::default(),
                    inner,
                    Target {
                        url: weavon_core::shared::text_owned(weavon_data::concat2("#", id)),
                        title: weavon_ast::Text::default(),
                    },
                ));
            } else {
                out.extend(inner);
            }
        } else if is_el(el, TEXT, "reference-mark") || is_el(el, TEXT, "reference-mark-start") {
            if let Some(name) = el.attr(TEXT, "name") {
                out.push(Inline::span(
                    Attr::new(name.to_owned(), Vec::new(), Vec::new()),
                    Vec::new(),
                ));
            }
        } else if is_el(el, TEXT, "reference-ref") {
            let inner = normalize_inlines(self.convert_inlines_raw(el, depth + 1)?);
            if let Some(ref_name) = el.attr(TEXT, "ref-name") {
                out.push(Inline::link(
                    Attr::default(),
                    inner,
                    Target {
                        url: weavon_core::shared::text_owned(weavon_data::concat2("#", ref_name)),
                        title: weavon_ast::Text::default(),
                    },
                ));
            } else {
                out.extend(inner);
            }
        } else if is_el(el, TEXT, "note") {
            if let Some(body) = el.child(TEXT, "note-body") {
                let blocks = self.convert_blocks(body, depth + 1)?;
                out.push(Inline::Note(blocks));
            }
        } else if is_el(el, TEXT, "bibliography-mark") {
            let id = weavon_ast::Text::new(el.attr(TEXT, "identifier").unwrap_or(""));
            let inner = normalize_inlines(self.convert_inlines_raw(el, depth + 1)?);
            let citation = Citation {
                id,
                prefix: Vec::new(),
                suffix: Vec::new(),
                mode: CitationMode::NormalCitation,
                note_num: 0,
                hash: 0,
            };
            out.push(Inline::cite(vec![citation], inner));
        } else if is_el(el, DRAW, "frame") {
            self.convert_frame(el, depth + 1, out)?;
        } else if is_el(el, OFFICE, "annotation")
            || is_el(el, TEXT, "change-start")
            || is_el(el, TEXT, "change-end")
            || is_el(el, TEXT, "change")
        {
        } else if is_el(el, TEXT, "sequence")
            || is_el(el, TEXT, "chapter")
            || is_el(el, TEXT, "variable-set")
            || is_el(el, TEXT, "variable-get")
            || is_el(el, TEXT, "user-field-get")
            || is_el(el, TEXT, "expression")
            || is_el(el, TEXT, "page-number")
            || is_el(el, TEXT, "page-count")
            || is_el(el, TEXT, "date")
            || is_el(el, TEXT, "time")
            || is_el(el, TEXT, "title")
            || is_el(el, TEXT, "author-name")
            || is_el(el, TEXT, "sequence-ref")
        {
            if el
                .attr(TEXT, "display")
                .is_some_and(|v| v.eq_ignore_ascii_case("none"))
            {
                return Ok(());
            }
            self.convert_inline_children(el, depth + 1, out)?;
        } else if el.name.ns.as_deref() == Some(DRAW) {
            // Shapes have no inline representation.
        } else {
            self.convert_inline_children(el, depth + 1, out)?;
        }
        Ok(())
    }

    fn hyperlink_url(&self, href: &str) -> weavon_ast::Text {
        if self.context.compat_mode() == CompatMode::Native
            && let Some(fragment) = href.strip_prefix('#')
        {
            let bookmark = if fragment.contains('%') {
                self.bookmark_ids.get(&percent_decode(fragment))
            } else {
                self.bookmark_ids.get(fragment)
            };
            if let Some(id) = bookmark {
                return text_owned(weavon_data::concat2("#", id));
            }
        }
        weavon_ast::Text::new(href)
    }

    fn convert_inlines_raw(&mut self, parent: &XmlElement, depth: usize) -> Result<Vec<Inline>> {
        let mut out = Vec::new();
        self.convert_inline_children(parent, depth, &mut out)?;
        Ok(out)
    }

    fn convert_inline_children(
        &mut self,
        parent: &XmlElement,
        depth: usize,
        out: &mut Vec<Inline>,
    ) -> Result<()> {
        self.check_depth(depth)?;
        for node in &parent.children {
            self.convert_inline_node(node, depth + 1, out)?;
        }
        Ok(())
    }

    fn convert_ruby(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Inline>) -> Result<()> {
        if let Some(base) = el.child(TEXT, "ruby-base") {
            self.convert_inline_children(base, depth, out)?;
        }
        if self.context.compat_mode().is_native()
            && let Some(reading) = el.child(TEXT, "ruby-text")
        {
            let reading = self.convert_inlines(reading, depth)?;
            if !reading.is_empty() {
                out.push(Inline::Str("(".into()));
                out.extend(reading);
                out.push(Inline::Str(")".into()));
            }
        }
        Ok(())
    }

    pub(super) fn convert_frame(
        &mut self,
        frame: &XmlElement,
        depth: usize,
        out: &mut Vec<Inline>,
    ) -> Result<()> {
        self.check_depth(depth)?;
        if let Some(obj) = frame.child(DRAW, "object") {
            let formula =
                if let Some(math) = obj.child(MATH, "math").or_else(|| obj.child_local("math")) {
                    FrameFormula::decode(math, self.max_depth)
                } else if let Some(href) = obj.attr(XLINK, "href") {
                    self.read_external_math_object(href)?
                } else {
                    FrameFormula::Fallback
                };
            match formula {
                FrameFormula::Formula(tex) => {
                    self.charge_repeated_bytes(tex.len())?;
                    out.push(Inline::Math(
                        MathType::DisplayMath,
                        weavon_core::shared::text_owned(tex),
                    ));
                    return Ok(());
                }
                FrameFormula::Omit => return Ok(()),
                FrameFormula::Fallback => {}
            }
        }

        if let Some(img) = frame.child(DRAW, "image")
            && let Some((attr, target)) = self.extract_frame_image(frame, img)?
        {
            let alt = self.image_description(frame).unwrap_or_default();
            out.push(Inline::image(attr, alt, target));
            return Ok(());
        }

        if let Some(tb) = frame.child(DRAW, "text-box") {
            for p in tb.elements() {
                if is_el(p, TEXT, "p") {
                    let inner = self.convert_inlines_raw(p, depth + 1)?;
                    out.extend(inner);
                }
            }
        }
        Ok(())
    }

    fn read_external_math_object(&mut self, href: &str) -> Result<FrameFormula> {
        let Some(archive) = self.archive.as_deref_mut() else {
            return Ok(FrameFormula::Fallback);
        };
        let clean = href
            .strip_prefix("./")
            .unwrap_or(href)
            .trim_end_matches('/');
        if !is_safe_media_path(clean) {
            return Ok(FrameFormula::Fallback);
        }
        let entry_path = weavon_data::concat2(clean, "/content.xml");
        let bytes = match archive.read(&entry_path) {
            Ok(Some(b)) => b,
            Ok(None) => return Ok(FrameFormula::Fallback),
            Err(err) => {
                return Err(crate::BoxError::from(Error::Parse(
                    weavon_core::shared::text_owned(weavon_data::concat4(
                        "Could not read ODT object '",
                        &entry_path,
                        "': ",
                        &(err).to_string(),
                    )),
                )));
            }
        };
        let Ok(text) = xml::decode_utf8(&bytes) else {
            return Ok(FrameFormula::Fallback);
        };
        let doc = match XmlBudget::for_document(self.context).parse(text, XmlOptions::default()) {
            Ok(doc) => doc,
            Err(error) => {
                return match error.native_refusal("ODT") {
                    Some(refusal) => Err(crate::BoxError::from(refusal)),
                    None => Ok(FrameFormula::Fallback),
                };
            }
        };
        if doc.root.name.local == "math" {
            Ok(FrameFormula::decode(&doc.root, self.max_depth))
        } else {
            Ok(FrameFormula::Fallback)
        }
    }

    pub(super) fn image_description(&self, frame: &XmlElement) -> Option<Vec<Inline>> {
        if !self.context.compat_mode().is_native() {
            return None;
        }
        let description = frame.child(SVG, "desc")?.all_text();
        let description = description.trim();
        if description.is_empty() {
            return None;
        }
        let mut alt = Vec::new();
        push_prose_text(description, &mut alt);
        Some(alt)
    }

    pub(super) fn extract_frame_image(
        &mut self,
        frame: &XmlElement,
        img: &XmlElement,
    ) -> Result<Option<(Attr, Target)>> {
        let mut kvs = Vec::new();
        if let Some(w) = frame.attr(SVG, "width") {
            kvs.push((
                weavon_core::shared::text_from("width"),
                weavon_core::shared::text_from(w),
            ));
        }
        if let Some(h) = frame.attr(SVG, "height") {
            kvs.push((
                weavon_core::shared::text_from("height"),
                weavon_core::shared::text_from(h),
            ));
        }
        let title = frame
            .child(SVG, "title")
            .map(|t| {
                let raw = t.all_text();
                auto_identifier(&[Inline::Str(raw)], Extensions::default())
            })
            .unwrap_or_default();

        let max_bytes =
            usize::try_from(self.context.limits.max_resource_size).unwrap_or(usize::MAX);
        if let Some(bin_el) = img.child(OFFICE, "binary-data")
            && let Some(bytes) = decode_inline_image((bin_el.all_text()).into_string(), max_bytes)?
        {
            let (_, mime_opt) = image_size_and_mime(&bytes, None);
            let mime = img
                .attr(DRAW, "mime-type")
                .or(mime_opt)
                .unwrap_or("application/octet-stream");
            let ext = ext_for_mime(mime);
            self.fodt_image_count += 1;
            let path = weavon_data::concat4(
                "Pictures/image",
                &weavon_data::usize_str(self.fodt_image_count),
                ".",
                ext,
            );
            self.context.media.insert(
                path.clone(),
                MediaItem {
                    mime_type: weavon_core::shared::text_from(mime),
                    contents: bytes,
                },
            );
            return Ok(Some((
                Attr::new(String::new(), Vec::new(), kvs),
                Target {
                    url: weavon_core::shared::text_owned(path),
                    title,
                },
            )));
        }

        let Some(href) = img.attr(XLINK, "href") else {
            return Ok(None);
        };

        // External relative path in ODT ZIP: strip one leading `../` (matches `imageRelative.native`).
        if !self.is_fodt
            && let Some(stripped) = href.strip_prefix("../")
        {
            return Ok(Some((
                Attr::new(String::new(), Vec::new(), kvs),
                Target {
                    url: weavon_core::shared::text_from(stripped),
                    title,
                },
            )));
        }

        if let Some(archive) = self.archive.as_deref_mut() {
            let entry_name = href.strip_prefix("./").unwrap_or(href);
            if is_safe_media_path(entry_name)
                && let Ok(Some(bytes)) = archive.read(entry_name)
            {
                let (_, mime_opt) = image_size_and_mime(&bytes, Some(entry_name));
                let mime = img
                    .attr(DRAW, "mime-type")
                    .or(mime_opt)
                    .unwrap_or("application/octet-stream");
                // The extractor hashes percent-encoded keys when it writes files.
                let key = if entry_name.contains('%') {
                    href
                } else {
                    entry_name
                };
                self.context.media.insert(
                    key,
                    MediaItem {
                        mime_type: weavon_core::shared::text_from(mime),
                        contents: bytes,
                    },
                );
            }
        }

        Ok(Some((
            Attr::new(String::new(), Vec::new(), kvs),
            Target {
                url: weavon_core::shared::text_from(href),
                title,
            },
        )))
    }
}

// ODF 1.3 Table 22. Leave mixed or nested spans unlabelled rather than assigning
// the Latin style property to Asian or complex-script text.
fn has_only_latin_text(el: &XmlElement) -> bool {
    !el.children.is_empty()
        && el.children.iter().all(|node| match node {
            XmlNode::Text(text) => text.chars().all(|ch| {
                ch.is_whitespace()
                    || matches!(
                        ch as u32,
                        0x0003..=0x001f | 0x0021..=0x009f | 0x00a1..=0x04ff
                        | 0x0530..=0x058f | 0x10a0..=0x10ff | 0x13a0..=0x16ff
                        | 0x1e00..=0x1fff | 0x2c60..=0x2c7f | 0x2c80..=0x2ce3
                        | 0xa720..=0xa7ff
                    )
            }),
            XmlNode::Element(_) => false,
        })
}

fn has_any_text_prop(props: TextProps) -> bool {
    props.bold
        || props.italic
        || props.underline
        || props.strikeout
        || matches!(props.vertical, Some(VerticalPos::Super | VerticalPos::Sub))
}

/// Applies ODF text formatting in Pandoc's exact nesting order:
/// `Superscript`/`Subscript` > `Emph` (italic or underline) > `Strong` > `Strikeout`.
pub(super) fn apply_text_props(mut inlines: Vec<Inline>, props: TextProps) -> Vec<Inline> {
    if props.strikeout {
        inlines = vec![Inline::Strikeout(inlines)];
    }
    if props.bold {
        inlines = vec![Inline::Strong(inlines)];
    }
    if props.italic || props.underline {
        inlines = vec![Inline::Emph(inlines)];
    }
    match props.vertical {
        Some(VerticalPos::Super) => inlines = vec![Inline::Superscript(inlines)],
        Some(VerticalPos::Sub) => inlines = vec![Inline::Subscript(inlines)],
        _ => {}
    }
    inlines
}

fn push_prose_text(text: &str, out: &mut Vec<Inline>) {
    let mut word = weavon_ast::Text::default();
    let mut in_space = matches!(
        out.last(),
        Some(Inline::Space | Inline::SoftBreak | Inline::LineBreak)
    );
    for ch in text.chars() {
        if ch == '\n' {
            if !word.is_empty() {
                out.push(Inline::Str(std::mem::take(&mut word)));
            }
            match out.last() {
                Some(Inline::LineBreak | Inline::SoftBreak) => {}
                Some(Inline::Space) => {
                    out.pop();
                    out.push(Inline::SoftBreak);
                }
                _ => out.push(Inline::SoftBreak),
            }
            in_space = true;
        } else if ch == ' ' || ch == '\t' || ch == '\r' {
            if !word.is_empty() {
                out.push(Inline::Str(std::mem::take(&mut word)));
            }
            if !in_space {
                out.push(Inline::Space);
                in_space = true;
            }
        } else {
            in_space = false;
            word.push(ch);
        }
    }
    if !word.is_empty() {
        out.push(Inline::Str(word));
    }
}

/// Merges adjacent `Inline::Str` tokens (e.g. across transparent `<text:soft-page-break/>`
/// or unstyled `<text:span>` boundaries) in O(n) time.
pub(super) fn normalize_inlines(inlines: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::with_capacity(inlines.len());
    for inline in inlines {
        match (out.last_mut(), inline) {
            (Some(Inline::Str(prev)), Inline::Str(next)) => prev.push_str(&next),
            (_, item) => out.push(item),
        }
    }
    out
}

pub(super) fn is_effectively_empty(inlines: &[Inline]) -> bool {
    inlines.iter().all(|i| match i {
        Inline::Space | Inline::SoftBreak => true,
        Inline::Str(s) => s.is_empty(),
        Inline::Emph(v)
        | Inline::Strong(v)
        | Inline::Strikeout(v)
        | Inline::Superscript(v)
        | Inline::Subscript(v) => is_effectively_empty(v),
        Inline::Span(b) => {
            let (_, v) = &**b;
            is_effectively_empty(v)
        }
        _ => false,
    })
}

/// Strips a leading `":"` or `": "` (or `"-"`) separator right after `<text:sequence>`
/// in a LibreOffice image caption (`"Abbildung 1: Image caption"` -> `"Image caption"`).
pub(super) fn strip_leading_caption_separator(inlines: Vec<Inline>) -> Vec<Inline> {
    let mut iter = inlines.into_iter().peekable();
    if let Some(Inline::Str(s)) = iter.peek() {
        let trimmed = s.trim_start_matches([':', '-', '.', ' ']);
        if trimmed.is_empty() {
            iter.next();
        } else if trimmed.len() != s.len() {
            let owned = trimmed.to_owned();
            iter.next();
            let mut rest = vec![Inline::Str(weavon_core::shared::text_owned(owned))];
            rest.extend(iter);
            return rest;
        }
    }
    while matches!(iter.peek(), Some(Inline::Space | Inline::SoftBreak)) {
        iter.next();
    }
    iter.collect()
}

fn decode_inline_image(mut encoded: String, max_bytes: usize) -> Result<Option<Vec<u8>>> {
    let too_large = || {
        crate::parse_err_fmt(format_args!(
            "ODT inline image exceeds limit of {max_bytes} bytes"
        ))
    };
    encoded.retain(|ch| !ch.is_ascii_whitespace());
    if (encoded.len() / 4).saturating_mul(3) > max_bytes.saturating_add(2) {
        return Err(crate::BoxError::from(too_large()));
    }
    let bytes = base64_decode(&encoded);
    if bytes.as_ref().is_some_and(|bytes| bytes.len() > max_bytes) {
        return Err(crate::BoxError::from(too_large()));
    }
    Ok(bytes)
}

fn space_count(el: &XmlElement) -> usize {
    let count = el.attr(TEXT, "c").unwrap_or("1").trim_start();
    let (negative, digits) = count
        .strip_prefix('-')
        .map_or((false, count), |s| (true, s));
    let (radix, digits) = if let Some(hex) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        (16, hex)
    } else if let Some(octal) = digits
        .strip_prefix("0o")
        .or_else(|| digits.strip_prefix("0O"))
    {
        (8, octal)
    } else {
        (10, digits)
    };
    let mut digits = digits.chars().map_while(|ch| ch.to_digit(radix));
    let Some(first) = digits.next() else {
        return 1;
    };
    // Pandoc reads the numeric prefix and wraps the result to a signed 64-bit integer.
    let count = digits.fold(i64::from(first), |count, digit| {
        count
            .wrapping_mul(i64::from(radix))
            .wrapping_add(i64::from(digit))
    });
    let count = if negative {
        count.wrapping_neg()
    } else {
        count
    };
    count.clamp(0, 1_000) as usize
}

fn ext_for_mime(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        _ => "bin",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::convert::convert_office_text;
    use crate::reader::styles::StyleTable;
    use weavon_archive::zip::Archive;
    use weavon_ast::Block;
    use weavon_core::{Context, ReaderOptions};

    #[test]
    fn external_formula_uses_image_only_for_unrecognized_objects() -> Result<()> {
        use weavon_archive::zip::{ArchiveLimits, ArchiveWriter};

        let mut context = Context::pure();
        let zip_error =
            |error: weavon_archive::zip::ArchiveError| Error::Parse(error.to_string().into());
        let mut archive = ArchiveWriter::new();
        for (name, xml) in [
            (
                "formula",
                format!(r#"<math xmlns="{MATH}"><mi>x</mi></math>"#),
            ),
            ("empty", format!(r#"<math xmlns="{MATH}"/>"#)),
            ("other", "<object/>".into()),
        ] {
            archive
                .write_deflated(&format!("{name}/content.xml"), xml.as_bytes())
                .map_err(zip_error)?;
        }
        let bytes = archive.finish().map_err(zip_error)?;
        let mut archive = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits))
            .map_err(zip_error)?;
        let mut content = format!(
            r#"<office:text xmlns:office="{OFFICE}" xmlns:text="{TEXT}" xmlns:draw="{DRAW}" xmlns:xlink="{XLINK}">"#
        );
        for name in ["formula", "empty", "other"] {
            content.push_str(&format!(
                r#"<text:p>{name}<draw:frame><draw:object xlink:href="./{name}/"/><draw:image xlink:href="fallback.png"/></draw:frame></text:p>"#
            ));
        }
        content.push_str("</office:text>");
        let content = XmlBudget::for_document(&context)
            .parse(&content, XmlOptions::default())
            .map_err(|error| Error::Parse(error.to_string().into()))?;
        let doc = convert_office_text(
            &content.root,
            &StyleTable::default(),
            Some(&mut archive),
            false,
            &ReaderOptions::default(),
            &mut context,
        )?;
        assert_eq!(
            doc.blocks,
            [
                Block::Para(vec![
                    Inline::Str("formula".into()),
                    Inline::Math(MathType::DisplayMath, "x".into()),
                ]),
                Block::Para(vec![Inline::Str("empty".into())]),
                Block::Para(vec![
                    Inline::Str("other".into()),
                    Inline::image(Attr::default(), Vec::new(), Target::new("fallback.png", "")),
                ]),
            ]
        );
        Ok(())
    }

    #[test]
    fn inline_image_size_limit_uses_decoded_bytes() {
        let encoded = "  Y  W J   j \n".repeat(4);
        assert_eq!(
            decode_inline_image(encoded.clone(), 12),
            Ok(Some(b"abcabcabcabc".to_vec()))
        );
        assert!(matches!(
            decode_inline_image(encoded, 11).map_err(Error::from),
            Err(Error::Parse(_))
        ));
    }
}
