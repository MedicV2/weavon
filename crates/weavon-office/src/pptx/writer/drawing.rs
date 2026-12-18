use weavon_archive::opc::Relationship;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;

use crate::CrateResult as Result;
use weavon_ast::{Block, Caption, Table};
use weavon_core::Diagnostic;
use weavon_core::shared::{stringify, stringify_blocks};
use weavon_vector::SvgLimits;

use super::super::reference::{
    Bounds, COLOR_OVERRIDE, Layout, NAMESPACES, Reference, relationship, relative_target,
};
use super::{DocumentState, Heading, Slide, attr, check_depth};

mod flatten;
mod runs;
mod shapes;
mod table;

use flatten::{Item, Notes, Paragraph, flatten, flatten_from};
use runs::{Style, make_run};

const SVG_RASTER_SCALE: f64 = 2.0;

pub(super) struct SlideOutput {
    pub xml: String,
    pub relationships: Vec<Relationship>,
    pub notes: Option<String>,
}

struct Builder<'a, 'b, 'c> {
    state: &'a mut DocumentState<'b, 'c>,
    reference: &'a mut Reference,
    relationships: Vec<Relationship>,
    slide: usize,
    layout: Layout,
    next_shape: usize,
    animations: Vec<(usize, usize)>,
    suppress_notes: bool,
    used_placeholders: Vec<usize>,
}

pub(super) fn draw_slide<'d>(
    state: &mut DocumentState<'_, 'd>,
    reference: &mut Reference,
    slide: &Slide<'d>,
    index: usize,
    metadata: &[String; 4],
    headings: &[Heading<'d>],
) -> Result<SlideOutput> {
    let mut builder = Builder::new(state, reference, index, slide.layout);
    let layout = slide.layout;
    let mut shapes = String::new();
    let background = if let Some(url) = slide.attr.and_then(|attr| attr.get("background-image")) {
        let id = builder.image_rel(url)?;
        weavon_data::concat3(
            "<p:bg><p:bgPr><a:blipFill><a:blip r:embed=\"",
            &id,
            "\" /><a:stretch><a:fillRect /></a:stretch></a:blipFill><a:effectLst /></p:bgPr></p:bg>",
        )
    } else {
        String::new()
    };
    if matches!(layout, Layout::Title) {
        if !metadata[0].is_empty() {
            let para = if builder.reference.imported {
                metadata_paragraph(&metadata[0], "")
            } else {
                builder.plain_paragraph(&metadata[0], "ctr", 3200, false)?
            };
            shapes.push_str(&builder.placeholder_shape(Some("ctrTitle"), 0, None, &para, &[]));
        }
        let subtitles = if builder.reference.imported {
            metadata_paragraph(&metadata[1], &metadata[2])
        } else {
            let mut subtitles = String::new();
            for line in std::iter::once(metadata[1].as_str())
                .chain(metadata[2].split('\n'))
                .filter(|line| !line.is_empty())
            {
                subtitles.push_str(&builder.plain_paragraph(line, "ctr", 2000, false)?);
            }
            subtitles
        };
        if !subtitles.is_empty() {
            shapes.push_str(&builder.placeholder_shape(Some("subTitle"), 1, None, &subtitles, &[]));
        }
        if !metadata[3].is_empty() {
            let para = if builder.reference.imported {
                metadata_paragraph(&metadata[3], "")
            } else {
                builder.plain_paragraph(&metadata[3], "ctr", 1600, false)?
            };
            shapes.push_str(&builder.placeholder_shape(Some("dt"), 10, None, &para, &[]));
        }
    } else if !slide.title.is_empty() || slide.toc {
        let title = if slide.toc {
            builder.plain_paragraph("Table of Contents", "", 3200, false)?
        } else {
            builder.paragraph(Paragraph::new(slide.title, 1), "", 3200)?
        };
        shapes.push_str(&builder.placeholder_shape(Some("title"), 0, None, &title, &[]));
    }
    if slide.toc {
        builder.suppress_notes = true;
        let mut paras = String::new();
        for (_, level, text, number) in headings
            .iter()
            .filter(|(_, level, _, _)| *level <= builder.state.options.toc_depth)
        {
            let id = builder.slide_link(*number);
            let run = builder.runs(
                text,
                1,
                Style {
                    link: Some(id),
                    ..Style::default()
                },
            )?;
            let level = level.saturating_sub(1).clamp(0, 8);
            {
                weavon_data::push_wrap_i64(&mut paras, "<a:p><a:pPr lvl=\"", level, "\" />");
                paras.push_str(&run);
                paras.push_str("</a:p>");
            }
            if paras.len() as u64 > super::output_limit(builder.state.context) {
                return Err(crate::BoxError::from(crate::app_err(
                    "PPTX exceeds the output limit",
                )));
            }
        }
        if !builder.state.endnotes.is_empty() && builder.state.options.toc_depth >= 1 {
            let link = builder.slide_link(builder.state.endnote_slide);
            let run = make_run(
                "Notes",
                Style {
                    link: Some(link),
                    ..Style::default()
                },
            );
            weavon_data::push3(&mut paras, "<a:p><a:pPr lvl=\"0\" />", &run, "</a:p>");
        }
        builder.suppress_notes = false;
        if !paras.is_empty() {
            let bounds = builder
                .reference
                .placeholder(layout, 1)
                .is_none()
                .then(|| builder.reference.bounds(layout, 1));
            shapes.push_str(&builder.placeholder_shape(Some(""), 1, bounds, &paras, &[]));
        }
    }
    let mut notes = Vec::new();
    let mut items = flatten(
        slide.body.iter().copied(),
        builder.state.options.incremental,
        builder.state.context.limits.max_nesting_depth,
        &mut notes,
    )?;
    let native = builder.reference.native;
    if (native || matches!(layout, Layout::Columns | Layout::Comparison))
        && let Some(Item::Columns(columns, depth, incremental)) = items.first()
    {
        let columns: Vec<_> = columns
            .iter()
            .filter_map(|block| match block {
                Block::Div(b) if b.0.has_class("column") => Some(&b.1),
                _ => None,
            })
            .collect();
        let count = if native {
            columns.len()
        } else {
            columns.len().min(2)
        };
        let slots = builder.reference.body_slots(layout).to_vec();
        let subdivide = native && (count >= 3 || slots.len() < count);
        let frame = builder.reference.content_frame();
        for (index, body) in columns.into_iter().take(count).enumerate() {
            let nested = flatten_from(
                body.iter(),
                *depth + 1,
                *incremental,
                builder.state.context.limits.max_nesting_depth,
                &mut notes,
            )?;
            let bounds = subdivide.then(|| split_column(frame, index, count));
            let slot = if subdivide {
                100 + index
            } else if native {
                slots.copy_at(index)
            } else {
                index + 1
            };
            builder.items(slot, &nested, &mut shapes, &mut notes, bounds)?;
        }
        items.remove_at(0);
    }
    if matches!(layout, Layout::Caption) && items.len() >= 2 {
        builder.items(2, &items[..1], &mut shapes, &mut notes, None)?;
        builder.items(1, &items[1..], &mut shapes, &mut notes, None)?;
    } else {
        let slot = if native {
            builder
                .reference
                .body_slots(layout)
                .first()
                .copied()
                .unwrap_or(1)
        } else {
            1
        };
        builder.items(slot, &items, &mut shapes, &mut notes, None)?;
    }
    let notes = builder.speaker_notes(&notes)?;
    builder.finish(&shapes, &background, notes)
}

fn split_column(frame: Bounds, index: usize, count: usize) -> Bounds {
    let count = count as i64;
    let index = index as i64;
    let gutter = (frame.w / count / 8).clamp(1, 260_000);
    let usable = (frame.w - gutter * (count - 1)).max(count);
    let start = usable * index / count;
    let end = usable * (index + 1) / count;
    Bounds {
        x: frame.x + start + gutter * index,
        w: (end - start).max(1),
        ..frame
    }
}

fn metadata_paragraph(text: &str, authors: &str) -> String {
    let style = Style {
        compact: true,
        ..Style::default()
    };
    let mut runs = String::new();
    if !text.is_empty() {
        runs.push_str(&make_run(text, style));
    }
    if !authors.is_empty() {
        if !text.is_empty() {
            runs.push_str("<a:br /><a:br />");
        }
        for (index, author) in authors.split('\n').enumerate() {
            if index > 0 {
                runs.push_str("<a:br />");
            }
            runs.push_str(&make_run(author, style));
        }
    }
    if runs.is_empty() {
        return runs;
    }
    weavon_data::concat3(
        "<a:p><a:pPr lvl=\"0\" indent=\"0\" marL=\"0\"><a:buNone /></a:pPr>",
        &runs,
        "</a:p>",
    )
}

pub(super) fn draw_endnotes(
    state: &mut DocumentState<'_, '_>,
    reference: &mut Reference,
) -> Result<SlideOutput> {
    let notes = std::mem::take(&mut state.endnotes);
    let layout = Layout::Content;
    let index = state.endnote_slide;
    let mut builder = Builder::new(state, reference, index, layout);
    builder.suppress_notes = true;
    let title = builder.plain_paragraph("Notes", "", 3200, false)?;
    let mut shapes = builder.placeholder_shape(Some("title"), 0, None, &title, &[]);
    let mut paras = String::new();
    let depth = builder.state.context.limits.max_nesting_depth;
    for (index, note) in notes.iter().enumerate() {
        let mut speaker_notes = Vec::new();
        let items = flatten(note.iter(), false, depth, &mut speaker_notes)?;
        let mut paragraphs = items.into_iter().filter_map(|item| match item {
            Item::Paragraph(para) => Some(para),
            _ => None,
        });
        let prefix = weavon_data::concat2(&weavon_data::usize_str(index + 1), ". ");
        if let Some(first) = paragraphs.next() {
            paras.push_str(&builder.paragraph_with_prefix(first, "", 2000, &prefix, false)?);
            for para in paragraphs {
                paras.push_str(&builder.paragraph(para, "", 2000)?);
            }
        } else {
            paras.push_str(&builder.plain_paragraph(prefix.trim_end(), "", 2000, false)?);
        }
    }
    let bounds = builder
        .reference
        .placeholder(layout, 1)
        .is_none()
        .then(|| builder.reference.bounds(layout, 1));
    shapes.push_str(&builder.placeholder_shape(Some(""), 1, bounds, &paras, &[]));
    builder.finish(&shapes, "", None)
}

impl<'a, 'b, 'c> Builder<'a, 'b, 'c> {
    fn new(
        state: &'a mut DocumentState<'b, 'c>,
        reference: &'a mut Reference,
        slide: usize,
        layout: Layout,
    ) -> Self {
        let link = relative_target(state.slide_paths.at(slide), reference.layout_path(layout));
        Self {
            state,
            reference,
            slide,
            layout,
            relationships: vec![relationship(1, "slideLayout", link, false)],
            next_shape: 2,
            animations: Vec::new(),
            suppress_notes: false,
            used_placeholders: Vec::new(),
        }
    }

    fn add_rel(&mut self, kind: &str, target: String, external: bool) -> usize {
        let id = self.relationships.len() + 1;
        self.relationships
            .push(relationship(id, kind, target, external));
        id
    }

    fn slide_link(&mut self, target: usize) -> (usize, bool) {
        let path = relative_target(
            self.state.slide_paths.at(self.slide),
            self.state.slide_paths.at(target),
        );
        (self.add_rel("slide", path, false), true)
    }

    fn resolve_media(&mut self, source: &str) -> Result<super::Media> {
        let media = self.state.media(self.reference, source)?;
        if !self.state.context.compat_mode().is_native() {
            return Ok(media);
        }
        if self
            .reference
            .overrides
            .get(&media.path)
            .is_some_and(|mime| mime == "image/png")
        {
            return Ok(media);
        }
        let is_svg_mime = self
            .reference
            .overrides
            .get(&media.path)
            .and_then(|mime| mime.split(';').next())
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("image/svg+xml"));
        let is_svg_ext = media.path.to_ascii_lowercase().ends_with(".svg")
            || source
                .split(['?', '#'])
                .next()
                .is_some_and(|path| path.to_ascii_lowercase().ends_with(".svg"));
        let is_svg_bytes = self.reference.parts.get(&media.path).is_some_and(|bytes| {
            let prefix = &bytes[..bytes.len().min(1024)];
            std::str::from_utf8(prefix).is_ok_and(|head| head.contains("<svg"))
        });
        if !is_svg_mime && !is_svg_ext && !is_svg_bytes {
            return Ok(media);
        }
        let Some(svg_bytes) = self.reference.parts.get(&media.path).cloned() else {
            return Ok(media);
        };
        let Ok((png_bytes, width, height, unsupported)) =
            weavon_vector::svg_to_png(&svg_bytes, SVG_RASTER_SCALE, &SvgLimits::default())
        else {
            return Ok(media);
        };
        if !unsupported.is_empty() {
            let mut features = Vec::new();
            for feat in &unsupported {
                if !features.contains(&feat.feature.as_str()) {
                    features.push(feat.feature.as_str());
                }
            }
            self.state.context.emit_diagnostic(Diagnostic::warning(
                "W_SVG_FEATURE_UNSUPPORTED",
                weavon_data::concat4(
                    "SVG '",
                    source,
                    "' uses unsupported feature(s) skipped during rasterization: ",
                    &(features.join(", ")),
                ),
            ));
        }
        if png_bytes.len() > svg_bytes.len() {
            self.state.charge(png_bytes.len() - svg_bytes.len())?;
        }
        self.reference.parts.remove(&media.path);
        self.reference.overrides.remove(&media.path);
        let png_path = self.reference.unused_path("ppt/media/image", "png");
        self.reference
            .overrides
            .insert(png_path.clone(), "image/png".into());
        self.reference.parts.insert(png_path.clone(), png_bytes);
        let png_media = super::Media {
            path: png_path,
            size: (width.max(1), height.max(1)),
        };
        for (_, cached) in &mut self.state.media_hashes {
            if cached.path == media.path {
                *cached = png_media.clone();
            }
        }
        for (_, cached) in &mut self.state.media_sources {
            if cached.path == media.path {
                *cached = png_media.clone();
            }
        }
        Ok(png_media)
    }

    fn image_rel(&mut self, source: &str) -> Result<String> {
        let media = self.resolve_media(source)?;
        let path = relative_target(self.state.slide_paths.at(self.slide), &media.path);
        Ok(weavon_data::prefix_u64(
            "rId",
            (self.add_rel("image", path, false)) as u64,
        ))
    }

    fn shape_id(&mut self) -> usize {
        while self
            .reference
            .layout_has_shape_id(self.layout, self.next_shape)
        {
            self.next_shape += 1;
        }
        let id = self.next_shape;
        self.next_shape += 1;
        id
    }

    fn finish(self, shapes: &str, background: &str, notes: Option<String>) -> Result<SlideOutput> {
        let timing = timing(&self.animations);
        let group = self.reference.slide_group(self.layout);
        let (namespaces, color) = if self.reference.imported {
            (self.reference.slide_namespaces(self.layout, shapes), "")
        } else {
            (NAMESPACES.to_owned(), COLOR_OVERRIDE)
        };
        let xml = weavon_data::concat_slices(&[
            "<p:sld ",
            &namespaces,
            "><p:cSld>",
            background,
            "<p:spTree>",
            group,
            shapes,
            "</p:spTree></p:cSld>",
            color,
            &timing,
            "</p:sld>",
        ]);
        self.state
            .charge(xml.len() + notes.as_ref().map_or(0, String::len))?;
        Ok(SlideOutput {
            xml,
            relationships: self.relationships,
            notes,
        })
    }

    fn items(
        &mut self,
        slot: usize,
        items: &[Item<'c>],
        shapes: &mut String,
        notes: &mut Notes<'c>,
        area: Option<Bounds>,
    ) -> Result<()> {
        let count = items
            .iter()
            .enumerate()
            .filter(|(index, item)| {
                !matches!(item, Item::Paragraph(_))
                    || *index == 0
                    || !matches!(items[index - 1], Item::Paragraph(_))
            })
            .count()
            .max(1);
        let layout = self.layout;
        let area = area.unwrap_or_else(|| self.reference.bounds(layout, slot));
        let mut index = 0;
        let mut shape = 0;
        let mut parts = 0usize;
        while index < items.len() {
            let mut bounds = area;
            bounds.y += area.h * shape as i64 / count as i64;
            bounds.h = (area.h / count as i64).max(1);
            let initial = shapes.len();
            match &items[index] {
                Item::Paragraph(_) => {
                    let mut paras = String::new();
                    let mut animation = Vec::new();
                    let mut paragraph = 0;
                    while let Some(Item::Paragraph(para)) = items.get(index) {
                        if para.animate {
                            animation.push(paragraph);
                        }
                        paras.push_str(&self.paragraph(*para, "", 2000)?);
                        index += 1;
                        paragraph += 1;
                    }
                    shapes.push_str(
                        &self.placeholder_shape(
                            Some(""),
                            slot,
                            (count != 1 || self.reference.placeholder(layout, slot).is_none())
                                .then_some(bounds),
                            &paras,
                            &animation,
                        ),
                    );
                }
                Item::Table(table, depth) => {
                    shapes.push_str(&self.table(table, *depth, bounds, slot)?);
                    index += 1;
                }
                Item::Picture(attr, alt, target, caption, depth) => {
                    let caption = caption
                        .map(|caption| {
                            if let Some(short) = &caption.short {
                                stringify(short)
                            } else {
                                stringify_blocks(&caption.long)
                            }
                        })
                        .unwrap_or_else(|| stringify(alt));
                    check_depth(*depth, self.state.context.limits.max_nesting_depth)?;
                    if !caption.is_empty() {
                        bounds.h = (bounds.h * 4 / 5).max(1);
                    }
                    shapes.push_str(&self.picture(attr, target, &caption, bounds, slot)?);
                    if !caption.is_empty() {
                        let para = self.plain_paragraph(&caption, "ctr", 1400, false)?;
                        bounds.y += bounds.h;
                        bounds.h = (bounds.h / 4).max(1);
                        shapes.push_str(&self.text_shape(None, 0, Some(bounds), &para, &[]));
                    }
                    index += 1;
                }
                Item::Columns(blocks, depth, incremental) => {
                    let nested = flatten_from(
                        blocks.iter(),
                        *depth + 1,
                        *incremental,
                        self.state.context.limits.max_nesting_depth,
                        notes,
                    )?;
                    self.items(slot, &nested, shapes, notes, Some(bounds))?;
                    index += 1;
                }
                Item::Raw(raw) => {
                    self.raw(raw)?;
                    shapes.push_str(raw);
                    index += 1;
                }
            }
            parts = parts.saturating_add(shapes.len() - initial);
            if parts as u64 > super::output_limit(self.state.context) {
                return Err(crate::BoxError::from(crate::app_err(
                    "PPTX exceeds the output limit",
                )));
            }
            shape += 1;
        }
        Ok(())
    }
}

fn math_shape(xml: String, has_math: bool) -> String {
    if has_math {
        weavon_data::concat3(
            "<mc:AlternateContent><mc:Choice Requires=\"a14\">",
            &xml,
            "</mc:Choice></mc:AlternateContent>",
        )
    } else {
        xml
    }
}

fn timing(animations: &[(usize, usize)]) -> String {
    if animations.is_empty() {
        return String::new();
    }
    let mut xml = String::from(
        r#"<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst><p:seq concurrent="1" nextAc="seek"><p:cTn id="2" dur="indefinite" nodeType="mainSeq"><p:childTnLst>"#,
    );
    let tpl = weavon_data::cold::get(weavon_data::cold::PPTX_TIMING);
    for (index, (shape, paragraph)) in animations.iter().copied().enumerate() {
        let event = (3 + index * 4) as u64;
        let vals = [
            event,
            event + 1,
            event + 2,
            event + 3,
            shape as u64,
            paragraph as u64,
        ];
        let mut rest = tpl;
        while let Some(pos) = rest.find('{') {
            xml.push_str(weavon_core::shared::str_to(rest, pos));
            let after = weavon_core::shared::str_from(rest, pos + 1);
            if let Some((digits, tail)) = after.split_once('}')
                && let Some(idx) = weavon_data::parse_usize(digits)
                && let Some(&val) = vals.get(idx)
            {
                weavon_data::push_u64(&mut xml, val);
                rest = tail;
            } else {
                xml.push('{');
                rest = after;
            }
        }
        xml.push_str(rest);
    }
    xml.push_str("</p:childTnLst></p:cTn>");
    for (condition, event) in [("prevCondLst", "onPrev"), ("nextCondLst", "onNext")] {
        weavon_data::push_slices(
            &mut xml,
            &[
                "<p:",
                condition,
                "><p:cond evt=\"",
                event,
                "\" delay=\"0\"><p:tgtEl><p:sldTgt /></p:tgtEl></p:cond></p:",
                condition,
                ">",
            ],
        );
    }
    xml.push_str("</p:seq></p:childTnLst></p:cTn></p:par></p:tnLst><p:bldLst>");
    let mut previous = None;
    for (shape, _) in animations {
        if previous != Some(*shape) {
            weavon_data::push_wrap_u64(
                &mut xml,
                "<p:bldP spid=\"",
                (*shape) as u64,
                "\" grpId=\"0\" uiExpand=\"1\" build=\"p\" />",
            );
            previous = Some(*shape);
        }
    }
    xml.push_str("</p:bldLst></p:timing>");
    xml
}
