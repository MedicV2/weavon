use weavon_archive::xml::{XmlBudget, XmlLimits};
use weavon_core::shared::IntoText as _;

use crate::package::PartXml;
use weavon_ast::{Attr, Target};
use weavon_core::LogMessage;

use super::super::super::reference::TREE;
use super::flatten::Bullet;
use super::runs::{length, number_style};
use super::*;

impl<'a, 'b, 'c> Builder<'a, 'b, 'c> {
    fn code_runs(&mut self, attr: &Attr, code: &str) -> Result<String> {
        let base = Style {
            code: true,
            ..Style::default()
        };
        let options = self.state.options;
        if let Some(name) = super::super::highlight::style_name(options)
            && !attr.classes.is_empty()
        {
            if self.state.highlight.is_none() {
                self.state.highlight =
                    Some(super::super::highlight::Highlight::new(options, name)?);
            }
            if let Some(highlight) = &self.state.highlight {
                let depth = self.state.context.limits.max_nesting_depth;
                match highlight
                    .registry
                    .highlight_classes(&attr.classes, code, depth)
                {
                    Some(Ok(code)) => {
                        let mut xml = String::new();
                        for (index, line) in code.lines.into_iter().enumerate() {
                            if index != 0 {
                                xml.push_str("<a:br />");
                            }
                            for (kind, text) in line {
                                let theme = &highlight.theme;
                                let mut style = Style {
                                    color: theme.default_color,
                                    ..base
                                };
                                if let Some(token) = theme.token_styles.get(&kind) {
                                    style.color = token.color.or(style.color);
                                    style.bold = token.bold;
                                    style.italic = token.italic;
                                    style.underline = token.underline;
                                }
                                xml.push_str(&make_run(&text, style));
                            }
                        }
                        return Ok(xml);
                    }
                    Some(Err(error)) => self
                        .state
                        .context
                        .report(LogMessage::CouldNotHighlight(error.into_text())),
                    None => {}
                }
            }
        }
        Ok(make_run(code, base))
    }

    pub(super) fn paragraph(
        &mut self,
        para: Paragraph<'c>,
        alignment: &str,
        size: u32,
    ) -> Result<String> {
        self.paragraph_with_prefix(para, alignment, size, "", false)
    }

    pub(super) fn paragraph_with_prefix(
        &mut self,
        para: Paragraph<'c>,
        alignment: &str,
        size: u32,
        prefix: &str,
        notes: bool,
    ) -> Result<String> {
        let imported = self.reference.imported && !notes;
        let style = Style {
            size: if imported {
                if para.quote { 2000 } else { 0 }
            } else {
                size
            },
            bold: imported && para.heading,
            compact: imported,
            ..Style::default()
        };
        let body = if let Some((attr, text)) = para.code {
            let code = self.code_runs(attr, text)?;
            if prefix.is_empty() {
                code
            } else {
                make_run(prefix, style) + &code
            }
        } else {
            self.runs_with_prefix(para.inlines, para.depth, style, prefix)?
        };
        let alignment = if alignment.is_empty() {
            String::new()
        } else {
            weavon_data::concat3(" algn=\"", alignment, "\"")
        };
        let level = para.indent.min(8);
        let space = if imported && para.heading {
            r#"<a:spcBef><a:spcPts val="3000" /></a:spcBef>"#
        } else {
            ""
        };
        let margin = if imported && para.quote { 1_270_000 } else { 0 };
        let properties = match para.bullet {
            Bullet::None if para.code.is_some() => weavon_data::concat5(
                "<a:pPr lvl=\"",
                &weavon_data::usize_str(level),
                "\" indent=\"0\"",
                &alignment,
                "><a:buNone /></a:pPr>",
            ),
            Bullet::None => weavon_data::concat_slices(&[
                "<a:pPr lvl=\"",
                &weavon_data::usize_str(level),
                "\" indent=\"0\" marL=\"",
                &weavon_data::i64_str((margin) as i64),
                "\"",
                &alignment,
                ">",
                space,
                "<a:buNone /></a:pPr>",
            ]),
            Bullet::Unordered => weavon_data::concat5(
                "<a:pPr lvl=\"",
                &weavon_data::usize_str(level),
                "\"",
                &alignment,
                " />",
            ),
            Bullet::Ordered(list, start) => {
                let kind = number_style(list);
                let number = list.start.clamp(1, 32767);
                let start = if (imported || start) && number != 1 {
                    weavon_data::wrap_i64(" startAt=\"", number, "\"")
                } else {
                    String::new()
                };
                if imported {
                    weavon_data::concat_slices(&[
                        "<a:pPr lvl=\"",
                        &weavon_data::usize_str(level),
                        "\"",
                        &alignment,
                        "><a:buAutoNum",
                        &start,
                        " type=\"",
                        &kind,
                        "\" /></a:pPr>",
                    ])
                } else {
                    let margin = 342_900 * (level + 1);
                    weavon_data::concat_slices(&[
                        "<a:pPr lvl=\"",
                        &weavon_data::usize_str(level),
                        "\" indent=\"-342900\" marL=\"",
                        &weavon_data::usize_str(margin),
                        "\"",
                        &alignment,
                        "><a:buAutoNum type=\"",
                        &kind,
                        "\"",
                        &start,
                        " /></a:pPr>",
                    ])
                }
            }
        };
        Ok(weavon_data::concat4("<a:p>", &properties, &body, "</a:p>"))
    }

    pub(super) fn plain_paragraph(
        &mut self,
        text: &str,
        alignment: &str,
        size: u32,
        notes: bool,
    ) -> Result<String> {
        let imported = self.reference.imported && !notes;
        let alignment = if alignment.is_empty() {
            String::new()
        } else {
            weavon_data::concat3(" algn=\"", alignment, "\"")
        };
        let run = make_run(
            text,
            Style {
                size: if imported { 0 } else { size },
                compact: imported,
                ..Style::default()
            },
        );
        Ok(weavon_data::concat5(
            "<a:p><a:pPr",
            &alignment,
            "><a:buNone /></a:pPr>",
            &run,
            "</a:p>",
        ))
    }

    pub(super) fn placeholder_shape(
        &mut self,
        kind: Option<&str>,
        slot: usize,
        bounds: Option<Bounds>,
        paras: &str,
        animate: &[usize],
    ) -> String {
        if let Some(placeholder) = self.reference.placeholder(self.layout, slot)
            && (!self.reference.native || {
                if self.used_placeholders.contains(&slot) {
                    false
                } else {
                    self.used_placeholders.push(slot);
                    true
                }
            })
        {
            // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> reuses the layout ID for each text shape in the slot.
            let id = placeholder.id;
            let xml = placeholder.draw(paras, bounds, kind == Some(""));
            self.animations
                .extend(animate.iter().map(|paragraph| (id, *paragraph)));
            math_shape(xml, paras.contains("<a14:m>"))
        } else {
            self.text_shape(kind, slot, bounds, paras, animate)
        }
    }

    pub(super) fn text_shape(
        &mut self,
        kind: Option<&str>,
        slot: usize,
        bounds: Option<Bounds>,
        paras: &str,
        animate: &[usize],
    ) -> String {
        let id = self.shape_id();
        self.animations
            .extend(animate.iter().map(|paragraph| (id, *paragraph)));
        let placeholder = match (kind, slot) {
            (Some(kind), 0) => weavon_data::concat3("<p:ph type=\"", kind, "\" />"),
            (Some(""), _) => weavon_data::wrap_u64("<p:ph idx=\"", (slot) as u64, "\" />"),
            (Some(kind), _) => weavon_data::concat5(
                "<p:ph type=\"",
                kind,
                "\" idx=\"",
                &weavon_data::usize_str(slot),
                "\" />",
            ),
            (None, _) => String::new(),
        };
        let bounds = bounds.map_or_else(String::new, |bounds| bounds.transform("a"));
        let box_kind = if kind.is_none() { r#" txBox="1""# } else { "" };
        let shape = if kind.is_none() {
            r#"<a:prstGeom prst="rect"><a:avLst /></a:prstGeom><a:noFill />"#
        } else {
            ""
        };
        let xml = weavon_data::concat_slices(&[
            "<p:sp><p:nvSpPr><p:cNvPr id=\"",
            &weavon_data::usize_str(id),
            "\" name=\"Text ",
            &weavon_data::usize_str(id),
            "\" /><p:cNvSpPr",
            box_kind,
            " /><p:nvPr>",
            &placeholder,
            "</p:nvPr></p:nvSpPr><p:spPr>",
            &bounds,
            shape,
            "</p:spPr><p:txBody><a:bodyPr /><a:lstStyle />",
            paras,
            "</p:txBody></p:sp>",
        ]);
        math_shape(xml, paras.contains("<a14:m>"))
    }

    pub(super) fn picture(
        &mut self,
        attributes: &Attr,
        target: &Target,
        caption: &str,
        mut area: Bounds,
        slot: usize,
    ) -> Result<String> {
        let media = self.resolve_media(&target.url)?;
        let path = relative_target(self.state.slide_paths.at(self.slide), &media.path);
        let rel = self.add_rel("image", path, false);
        let id = self.shape_id();
        let name = if target.title.is_empty() {
            weavon_data::prefix_u64("Picture ", (id) as u64)
        } else {
            attr(&target.title)
        };
        let caption = attr(caption);
        let ratio = f64::from(media.size.0.max(1)) / f64::from(media.size.1.max(1));
        let max_width =
            length(attributes.get("width"), area.w, self.state.options.dpi).unwrap_or(area.w);
        let max_height =
            length(attributes.get("height"), area.h, self.state.options.dpi).unwrap_or(area.h);
        let w = max_width.min((max_height as f64 * ratio) as i64).max(1);
        let h = max_height.min((w as f64 / ratio) as i64).max(1);
        area.x += (area.w - w) / 2;
        area.y += (area.h - h) / 2;
        area.w = w;
        area.h = h;
        let position = area.transform("a");
        let placeholder = if self.reference.native {
            weavon_data::wrap_u64("<p:nvPr><p:ph idx=\"", (slot) as u64, "\" /></p:nvPr>")
        } else {
            "<p:nvPr />".to_owned()
        };
        Ok(weavon_data::concat_slices(&[
            "<p:pic><p:nvPicPr><p:cNvPr id=\"",
            &weavon_data::usize_str(id),
            "\" name=\"",
            &name,
            "\" descr=\"",
            &caption,
            "\" /><p:cNvPicPr><a:picLocks noChangeAspect=\"1\" /></p:cNvPicPr>",
            &placeholder,
            "</p:nvPicPr><p:blipFill><a:blip r:embed=\"rId",
            &weavon_data::usize_str(rel),
            "\" /><a:stretch><a:fillRect /></a:stretch></p:blipFill><p:spPr>",
            &position,
            "<a:prstGeom prst=\"rect\"><a:avLst /></a:prstGeom></p:spPr></p:pic>",
        ]))
    }

    pub(super) fn speaker_notes(&mut self, notes: &Notes<'c>) -> Result<Option<String>> {
        if notes.is_empty() {
            return Ok(None);
        }
        self.suppress_notes = true;
        let mut paragraphs = String::new();
        let mut pending: Vec<_> = notes.iter().rev().copied().collect();
        let max_depth = self.state.context.limits.max_nesting_depth;
        let relationship_count = self.relationships.len();
        while let Some((blocks, depth)) = pending.pop() {
            let mut children = Vec::new();
            let items = flatten_from(blocks.iter(), depth, false, max_depth, &mut children)?;
            for item in items {
                if let Item::Paragraph(para) = item {
                    paragraphs.push_str(&self.paragraph_with_prefix(para, "", 1200, "", true)?);
                }
            }
            pending.extend(children.into_iter().rev());
        }
        self.relationships.truncate(relationship_count);
        let body = self.text_shape(Some("body"), 1, None, &paragraphs, &[]);
        let number = self.plain_paragraph(&(self.slide + 1).to_string(), "", 1200, true)?;
        let number = self.text_shape(Some("sldNum"), 2, None, &number, &[]);
        Ok(Some(weavon_data::concat_slices(&[
            "<p:notes ",
            NAMESPACES,
            "><p:cSld><p:spTree>",
            TREE,
            &body,
            &number,
            "</p:spTree></p:cSld>",
            COLOR_OVERRIDE,
            "</p:notes>",
        ])))
    }

    pub(super) fn raw(&self, raw: &str) -> Result<()> {
        let budget = XmlBudget::new(XmlLimits::from_conversion_limits(
            &self.state.context.conversion_limits(),
        ));
        if raw.len() as u64 > super::super::output_limit(self.state.context) {
            return Err(crate::BoxError::from(crate::app_err(
                "PPTX exceeds the output limit",
            )));
        }
        let input = weavon_data::concat5("<root ", NAMESPACES, ">", raw, "</root>");
        (PartXml::parse(&input, &budget)
            .map(|_| ())
            .map_err(|error| {
                crate::app_err_fmt(format_args!("Invalid Open XML: {}", error.format_pandoc()))
            }))
        .map_err(Into::into)
    }
}
