use weavon_ast::{
    Format, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, MathType, QuoteType, Text,
};
use weavon_core::LogMessage;

use super::*;

pub(super) fn length(value: Option<&str>, area: i64, dpi: i64) -> Option<i64> {
    let value = value?;
    let index = value
        .find(|ch: char| ch != '.' && !ch.is_ascii_digit())
        .unwrap_or(value.len());
    let (value, unit) = value.split_at(index);
    let value = weavon_data::parse_f64(value)?;
    let scale = weavon_ast::match_name! { unit,
        "%" => area as f64 / 100.0,
        "in" => 914_400.0,
        "cm" => 360_000.0,
        "mm" => 36_000.0,
        "pt" => 12_700.0,
        "" | "px" => 914_400.0 / dpi.max(1) as f64,
        _ => return None,
    };
    Some(((value * scale) as i64).clamp(1, area))
}

pub(super) fn number_style(list: ListAttributes) -> String {
    let style = match list.style {
        ListNumberStyle::LowerRoman => "romanLc",
        ListNumberStyle::UpperRoman => "romanUc",
        ListNumberStyle::LowerAlpha => "alphaLc",
        ListNumberStyle::UpperAlpha => "alphaUc",
        _ => "arabic",
    };
    let delim = match list.delim {
        ListNumberDelim::OneParen => "ParenR",
        ListNumberDelim::TwoParens => "ParenBoth",
        _ => "Period",
    };
    weavon_data::concat2(style, delim)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Style {
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) underline: bool,
    pub(super) strike: bool,
    pub(super) caps: bool,
    pub(super) code: bool,
    pub(super) color: Option<weavon_highlight::Color>,
    pub(super) baseline: i32,
    pub(super) size: u32,
    pub(super) link: Option<(usize, bool)>,
    pub(super) compact: bool,
}

enum Run<'a> {
    Inline(&'a Inline, usize, Style),
    Text(&'a str, Style),
}

impl<'c> Builder<'_, '_, 'c> {
    pub(super) fn runs(
        &mut self,
        inlines: &'c [Inline],
        depth: usize,
        base: Style,
    ) -> Result<String> {
        self.runs_with_prefix(inlines, depth, base, "")
    }

    pub(super) fn runs_with_prefix(
        &mut self,
        inlines: &'c [Inline],
        depth: usize,
        base: Style,
        prefix: &str,
    ) -> Result<String> {
        let mut work: Vec<_> = inlines
            .iter()
            .rev()
            .map(|inline| Run::Inline(inline, depth, base))
            .collect();
        let mut xml = String::new();
        let mut run = prefix.to_owned();
        let mut previous = base;
        let limit = super::super::output_limit(self.state.context);
        let max_depth = self.state.context.limits.max_nesting_depth;
        while let Some(item) = work.pop() {
            if xml.len().saturating_add(run.len()) as u64 > limit {
                return Err(crate::BoxError::from(crate::app_err(
                    "PPTX exceeds the output limit",
                )));
            }
            let (text, style) = match item {
                Run::Text(text, style) => (text, style),
                Run::Inline(inline, level, mut style) => {
                    check_depth(level, max_depth)?;
                    let children = match inline {
                        Inline::Str(text) => {
                            push_text(&mut xml, &mut run, &mut previous, text, style);
                            continue;
                        }
                        Inline::Code(b) => {
                            let (_, text) = &**b;
                            style.code = true;
                            push_text(&mut xml, &mut run, &mut previous, text, style);
                            continue;
                        }
                        Inline::Space | Inline::SoftBreak => {
                            push_text(&mut xml, &mut run, &mut previous, " ", style);
                            continue;
                        }
                        Inline::LineBreak => {
                            flush_run(&mut xml, &mut run, previous);
                            xml.push_str("<a:br />");
                            continue;
                        }
                        Inline::Emph(children) => {
                            style.italic = true;
                            children
                        }
                        Inline::Strong(children) => {
                            style.bold = true;
                            children
                        }
                        Inline::Underline(children) => {
                            style.underline = true;
                            children
                        }
                        Inline::Strikeout(children) => {
                            style.strike = true;
                            children
                        }
                        Inline::SmallCaps(children) => {
                            style.caps = true;
                            children
                        }
                        Inline::Superscript(children) => {
                            style.baseline = 30000;
                            children
                        }
                        Inline::Subscript(children) => {
                            style.baseline = -25000;
                            children
                        }
                        Inline::Image(b) => {
                            let (_, children, _) = &**b;
                            children
                        }
                        Inline::Span(b) => {
                            let (_, children) = &**b;
                            children
                        }
                        Inline::Cite(b) => {
                            let (_, children) = &**b;
                            children
                        }
                        Inline::Link(b) => {
                            let (_, children, target) = &**b;
                            if !self.suppress_notes {
                                style.link = if let Some(name) = target.url.strip_prefix('#') {
                                    let slide = self
                                        .state
                                        .heading_slides
                                        .iter()
                                        .rfind(|&&(k, _)| k == name)
                                        .map(|&(_, slide)| slide);
                                    slide.map(|slide| self.slide_link(slide))
                                } else {
                                    Some((
                                        self.add_rel("hyperlink", target.url.to_string(), true),
                                        false,
                                    ))
                                };
                            }
                            children
                        }
                        Inline::Quoted(kind, children) => {
                            let (left, right) = match kind {
                                QuoteType::SingleQuote => ("‘", "’"),
                                QuoteType::DoubleQuote => ("“", "”"),
                            };
                            work.push(Run::Text(right, style));
                            work.extend(
                                children
                                    .iter()
                                    .rev()
                                    .map(|child| Run::Inline(child, level + 1, style)),
                            );
                            push_text(&mut xml, &mut run, &mut previous, left, style);
                            continue;
                        }
                        Inline::Math(kind, text) => {
                            self.push_math(&mut xml, &mut run, &mut previous, style, *kind, text);
                            continue;
                        }
                        Inline::Note(blocks) => {
                            if !self.suppress_notes {
                                self.state.endnotes.push(blocks);
                                let number = self.state.endnotes.len().to_string();
                                style.baseline = 30000;
                                style.link = Some(self.slide_link(self.state.endnote_slide));
                                push_text(&mut xml, &mut run, &mut previous, &number, style);
                            }
                            continue;
                        }
                        Inline::RawInline(b) => {
                            let (Format(format), raw) = &**b;
                            if format == "openxml" {
                                self.raw(raw)?;
                                flush_run(&mut xml, &mut run, previous);
                                xml.push_str(raw);
                            }
                            continue;
                        }
                    };
                    work.extend(
                        children
                            .iter()
                            .rev()
                            .map(|child| Run::Inline(child, level + 1, style)),
                    );
                    continue;
                }
            };
            push_text(&mut xml, &mut run, &mut previous, text, style);
        }
        flush_run(&mut xml, &mut run, previous);
        if xml.len() as u64 > limit {
            return Err(crate::BoxError::from(crate::app_err(
                "PPTX exceeds the output limit",
            )));
        }
        Ok(xml)
    }

    fn push_math(
        &mut self,
        xml: &mut String,
        run: &mut String,
        previous: &mut Style,
        style: Style,
        kind: MathType,
        text: &Text,
    ) {
        match weavon_math::to_omml(kind, text, self.state.context.limits.max_nesting_depth) {
            Ok(math) => {
                flush_run(xml, run, *previous);
                xml.push_str("<a14:m>");
                // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> declares the math namespace on the outer math element.
                let namespace =
                    r#" xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">"#;
                if kind == MathType::DisplayMath {
                    xml.push_str("<m:oMathPara");
                    xml.push_str(namespace);
                    xml.push_str(r#"<m:oMathParaPr><m:jc m:val="center" /></m:oMathParaPr>"#);
                    xml.push_str(&math);
                    xml.push_str("</m:oMathPara>");
                } else if let Some(rest) = math.strip_prefix("<m:oMath>") {
                    xml.push_str("<m:oMath");
                    xml.push_str(namespace);
                    xml.push_str(rest);
                } else {
                    xml.push_str(&math);
                }
                xml.push_str("</a14:m>");
            }
            Err(error) => {
                self.state
                    .context
                    .report(LogMessage::CouldNotConvertTexMath(
                        text.clone(),
                        weavon_core::shared::text_owned(error.detail(text)),
                    ));
                let delimiter = if kind == MathType::DisplayMath {
                    "$$"
                } else {
                    "$"
                };
                flush_run(xml, run, *previous);
                push_text(
                    xml,
                    run,
                    previous,
                    &weavon_data::concat3(delimiter, text, delimiter),
                    style,
                );
                flush_run(xml, run, *previous);
            }
        }
    }
}

fn push_text(xml: &mut String, run: &mut String, previous: &mut Style, text: &str, style: Style) {
    if *previous != style {
        flush_run(xml, run, *previous);
        *previous = style;
    }
    run.push_str(text);
}

fn flush_run(xml: &mut String, run: &mut String, style: Style) {
    if !run.is_empty() {
        xml.push_str(&make_run(run, style));
        run.clear();
    }
}

pub(super) fn make_run(text: &str, style: Style) -> String {
    let mut xml = String::from("<a:r><a:rPr");
    for (enabled, attribute) in [
        (style.bold, r#" b="1""#),
        (style.italic, r#" i="1""#),
        (style.underline, r#" u="sng""#),
        (style.strike, r#" strike="sngStrike""#),
        (style.caps, r#" cap="small""#),
    ] {
        if enabled {
            xml.push_str(attribute);
        }
    }
    if style.baseline != 0 {
        weavon_data::push_wrap_i64(&mut xml, " baseline=\"", i64::from(style.baseline), "\"");
    }
    if style.size != 0 {
        weavon_data::push_wrap_u64(&mut xml, " sz=\"", u64::from(style.size), "\"");
    }
    if style.compact && style.color.is_none() && !style.code && style.link.is_none() {
        xml.push_str(" /><a:t>");
        escape_content(text, &mut xml);
        xml.push_str("</a:t></a:r>");
        return xml;
    }
    xml.push('>');
    if let Some(color) = style.color {
        let weavon_highlight::Color { r, g, b } = color;
        xml.push_str("<a:solidFill><a:srgbClr val=\"");
        weavon_data::push_rgb_hex(&mut xml, r, g, b, true);
        xml.push_str("\" /></a:solidFill>");
    }
    if style.code {
        xml.push_str(r#"<a:latin typeface="Courier" />"#);
    }
    if let Some((id, slide)) = style.link {
        let action = if slide {
            r#" action="ppaction://hlinksldjump""#
        } else {
            ""
        };
        {
            weavon_data::push_wrap_u64(&mut xml, "<a:hlinkClick r:id=\"rId", (id) as u64, "\"");
            xml.push_str(action);
            xml.push_str(" />");
        }
    }
    xml.push_str("</a:rPr><a:t>");
    escape_content(text, &mut xml);
    xml.push_str("</a:t></a:r>");
    xml
}

pub(in crate::pptx::writer) fn escape_content(text: &str, xml: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => xml.push_str("&amp;"),
            '<' => xml.push_str("&lt;"),
            '>' => xml.push_str("&gt;"),
            '"' => xml.push_str("&quot;"),
            '\'' => xml.push_str("&#39;"),
            ch if invalid_xml_char(ch) => {}
            ch => xml.push(ch),
        }
    }
}

fn invalid_xml_char(ch: char) -> bool {
    matches!(ch, '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}')
}
