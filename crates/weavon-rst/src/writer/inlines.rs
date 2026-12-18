use crate::CrateResult as Result;
use std::borrow::Cow;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Format, Inline, MathType, QuoteType, Target};
use weavon_core::shared::stringify;
use weavon_core::{Extension, FormatId, LogMessage, WrapOption};
use weavon_layout::{Doc, blankline, cr, hcat, literal, nest, space, split_edges, vcat};

use super::{Image, Style, Writer};

/// The characters that [`escape`] can put a backslash before, other than the
/// backslash.
const MARKUP: [char; 4] = ['*', '`', '_', '|'];

fn escape(text: &str) -> Cow<'_, str> {
    if !text.contains(|c| c == '\\' || MARKUP.contains(&c)) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut prev = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let before = prev.is_none_or(|c: char| c.is_whitespace() || "-:/'\"<([{".contains(c));
        let after = chars.peek().is_none_or(|next| {
            next.is_whitespace()
                || "-:/'\">)]}.,;!?".contains(*next)
                || c == '_' && matches!(next, '_' | '*' | '`' | '|')
        });
        let standalone_backtick =
            c == '`' && prev.is_none() && chars.peek().is_some_and(|c| c.is_whitespace());
        if c == '\\'
            || !standalone_backtick
                && MARKUP.contains(&c)
                && (after || before && !chars.peek().is_some_and(|c| c.is_whitespace()))
        {
            out.push('\\');
        }
        out.push(c);
        prev = Some(c);
    }
    Cow::Owned(out)
}

/// Returns `None` when `text` has no character that changes.
fn escape_smart(mut text: &str) -> Option<String> {
    if !text.contains([
        '-', '.', '"', '\'', '\u{2019}', '\u{2026}', '\u{2013}', '\u{2014}',
    ]) {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    while let Some(c) = text.chars().next() {
        text = weavon_core::shared::str_from(text, c.len_utf8());
        match c {
            '-' | '.' => {
                let run = text.bytes().take_while(|&next| next == c as u8).count();
                text = weavon_core::shared::str_from(text, run);
                let len = run + 1;
                let minimum = if c == '-' { 2 } else { 3 };
                if len >= minimum {
                    for _ in 0..=len - minimum {
                        out.push('\\');
                        out.push(c);
                    }
                    out.extend(std::iter::repeat_n(c, minimum - 1));
                } else {
                    out.extend(std::iter::repeat_n(c, len));
                }
            }
            '"' | '\'' => {
                out.push('\\');
                out.push(c);
            }
            '\u{2019}' => out.push('\''),
            '\u{2026}' => out.push_str("..."),
            '\u{2013}' => out.push_str("--"),
            '\u{2014}' => out.push_str("---"),
            _ => out.push(c),
        }
    }
    Some(out)
}

fn wrap(start: &str, body: Doc, end: &str) -> Doc {
    literal(start) + body + literal(end)
}

fn markup(inline: &Inline) -> bool {
    matches!(
        inline,
        Inline::Emph(_)
            | Inline::Underline(_)
            | Inline::Strong(_)
            | Inline::Subscript(_)
            | Inline::Superscript(_)
            | Inline::Code(..)
            | Inline::Math(MathType::InlineMath, _)
            | Inline::Image(..)
            | Inline::Link(..)
    )
}

fn starts(inline: &Inline) -> Option<char> {
    match inline {
        Inline::Str(text) => text.chars().next(),
        Inline::Space | Inline::SoftBreak | Inline::LineBreak => Some(' '),
        Inline::Emph(ils) | Inline::Strong(ils) | Inline::Underline(ils)
            if matches!(ils.first(), Some(Inline::Space)) =>
        {
            Some(' ')
        }
        _ => None,
    }
}

fn ends(inline: &Inline) -> Option<char> {
    match inline {
        Inline::Str(text) => text.chars().next_back(),
        Inline::Space | Inline::SoftBreak | Inline::LineBreak => Some(' '),
        Inline::Emph(ils) | Inline::Strong(ils) | Inline::Underline(ils)
            if matches!(ils.last(), Some(Inline::Space)) =>
        {
            Some(' ')
        }
        _ => None,
    }
}

fn starts_with_space(inline: &Inline) -> bool {
    matches!(
        inline,
        Inline::Emph(ils) | Inline::Strong(ils) | Inline::Underline(ils)
            if matches!(ils.first(), Some(Inline::Space))
    )
}

fn ends_with_space(inline: &Inline) -> bool {
    matches!(
        inline,
        Inline::Emph(ils) | Inline::Strong(ils) | Inline::Underline(ils)
            if matches!(ils.last(), Some(Inline::Space))
    )
}

impl Writer<'_> {
    pub(super) fn inlines(&mut self, ils: &[Inline], depth: usize) -> Result<Doc> {
        self.inline_sequence(ils.iter(), depth)
    }

    fn styled_inlines(&mut self, style: Style, ils: &[Inline], depth: usize) -> Result<Doc> {
        let outer = std::mem::replace(&mut self.style, style);
        let body = self.inlines(ils, depth);
        self.style = outer;
        body
    }

    fn inline_sequence<'i>(
        &mut self,
        ils: impl IntoIterator<Item = &'i Inline>,
        depth: usize,
    ) -> Result<Doc> {
        let mut iter = ils.into_iter();
        self.inline_sequence_dyn(&mut iter, depth)
    }

    #[inline(never)]
    fn inline_sequence_dyn(
        &mut self,
        ils: &mut dyn Iterator<Item = &Inline>,
        depth: usize,
    ) -> Result<Doc> {
        self.check_depth(depth)?;
        let mut docs = Vec::new();
        let mut previous = None;
        for inline in ils {
            if let Some(before) = previous {
                let left = markup(inline)
                    && !starts_with_space(inline)
                    && (markup(before) && !ends_with_space(before)
                        || ends(before)
                            .is_none_or(|c| !(c.is_whitespace() || "-:/<([{\"'".contains(c))));
                let right = markup(before)
                    && !ends_with_space(before)
                    && starts(inline)
                        .is_none_or(|c| !(c.is_whitespace() || "-:/>)]}.,;!?\"'".contains(c)));
                let note = markup(before) && matches!(inline, Inline::Note(_));
                if left || right || note {
                    docs.push(literal("\\ "));
                }
            }
            docs.push(self.inline(inline, depth + 1)?);
            previous = Some(inline);
        }
        Ok(hcat(docs))
    }

    fn inline(&mut self, inline: &Inline, depth: usize) -> Result<Doc> {
        Ok(match inline {
            Inline::Str(s) => {
                let text = escape(s);
                let smart = self.options.extensions.contains(Extension::Smart);
                match smart.then(|| escape_smart(&text)).flatten() {
                    Some(smart) => literal(smart),
                    None => literal(text),
                }
            }
            Inline::Space => space(),
            Inline::SoftBreak if self.options.wrap_text == WrapOption::WrapPreserve => cr(),
            Inline::SoftBreak => space(),
            Inline::LineBreak => cr(),
            Inline::Emph(ils)
            | Inline::Strong(ils)
            | Inline::Underline(ils)
            | Inline::Strikeout(ils)
            | Inline::Subscript(ils)
            | Inline::Superscript(ils)
                if self.in_citation || self.style != Style::Marked =>
            {
                let style = match self.style {
                    Style::Marked => Style::Marked,
                    Style::Unmarked | Style::TextOnly => Style::TextOnly,
                };
                self.styled_inlines(style, ils, depth)?
            }
            Inline::Emph(ils) => self.styled(ils, depth, "*", true)?,
            Inline::Underline(ils) => self.styled(ils, depth, "*", false)?,
            Inline::Strong(ils) => self.styled(ils, depth, "**", false)?,
            Inline::Strikeout(ils) => wrap("[STRIKEOUT:", literal(escape(&stringify(ils))), "]"),
            Inline::Subscript(ils) => wrap(":sub:`", literal(escape(&stringify(ils))), "`"),
            Inline::Superscript(ils) => wrap(":sup:`", literal(escape(&stringify(ils))), "`"),
            Inline::Span(b) if b.0.has_class("mark") => {
                wrap(":mark:`", self.inlines(&b.1, depth)?, "`")
            }
            Inline::SmallCaps(ils) => self.inlines(ils, depth)?,
            Inline::Span(b) => self.styled_inlines(Style::Marked, &b.1, depth)?,
            Inline::Cite(b) => {
                let (_, ils) = &**b;
                let was_in_citation = std::mem::replace(&mut self.in_citation, true);
                let body = self.inlines(ils, depth);
                self.in_citation = was_in_citation;
                body?
            }
            Inline::Quoted(kind, ils) => {
                let smart = self.options.extensions.contains(Extension::Smart);
                let (start, end) = match (kind, smart) {
                    (QuoteType::SingleQuote, true) => ("'", "'"),
                    (QuoteType::DoubleQuote, true) => ("\"", "\""),
                    (QuoteType::SingleQuote, false) => ("‘", "’"),
                    (QuoteType::DoubleQuote, false) => ("“", "”"),
                };
                wrap(start, self.styled_inlines(Style::Marked, ils, depth)?, end)
            }
            Inline::Code(b) => {
                let (attr, text) = &**b;
                if let Some(role) = attr
                    .get("role")
                    .filter(|_| attr.has_class("interpreted-text"))
                {
                    return Ok(literal(crate::concat_slices(&[":", role, ":`", text, "`"])));
                }
                let text = text.trim_matches([' ', '\t', '\n', '\r']);
                if text.contains('`') {
                    literal(crate::concat_slices(&[":literal:`", &escape(text), "`"]))
                } else {
                    literal(crate::concat_slices(&["``", text, "``"]))
                }
            }
            Inline::Math(MathType::InlineMath, s) => {
                literal(crate::concat_slices(&[":math:`", s, "`"]))
            }
            Inline::Math(MathType::DisplayMath, s) => {
                let math = if s.contains('\n') {
                    literal(".. math::").above_blank(nest(3, literal(s)))
                } else {
                    literal(crate::concat_slices(&[".. math:: ", s]))
                };
                blankline() + math + blankline()
            }
            Inline::RawInline(b) if b.0 == FormatId::Rst => literal(&b.1),
            Inline::RawInline(b) if is_tex(&b.0) => {
                self.raw_tex = true;
                literal(crate::concat_slices(&[":raw-latex:`", &b.1, "`"]))
            }
            Inline::RawInline(..) => {
                let text =
                    weavon_native::show_inline(inline, self.context.limits.max_nesting_depth);
                self.context.report(LogMessage::InlineNotRendered(text));
                Doc::default()
            }
            Inline::Link(b) => {
                let (_, label, target) = &**b;
                if let [Inline::Image(b)] = label.as_slice() {
                    let (a, alt, image) = &**b;
                    self.image(a, alt, image, Some(&target.url), depth)?
                } else {
                    self.link(label, target, depth)?
                }
            }
            Inline::Image(b) if self.style == Style::TextOnly => self.inlines(&b.1, depth)?,
            Inline::Image(b) => {
                let (a, label, target) = &**b;
                self.image(a, label, target, None, depth)?
            }
            Inline::Note(blocks) => {
                let number = self.notes.len() + 1;
                self.check_depth(depth)?;
                self.notes.push((blocks.clone(), depth));
                literal(crate::concat_slices(&[
                    " [",
                    &crate::usize_str(number),
                    "]_",
                ]))
            }
        })
    }

    fn styled(
        &mut self,
        ils: &[Inline],
        depth: usize,
        mark: &str,
        split_strong: bool,
    ) -> Result<Doc> {
        let mut lead = 0;
        let mut outer_lead_space = false;
        while let Some(Inline::Space | Inline::SoftBreak) = ils.get(lead) {
            outer_lead_space |= matches!(ils.get(lead), Some(Inline::Space));
            lead += 1;
        }
        let mut tail = ils.len();
        let mut outer_tail_space = false;
        while tail > lead && matches!(ils.get(tail - 1), Some(Inline::Space | Inline::SoftBreak)) {
            outer_tail_space |= matches!(ils.get(tail - 1), Some(Inline::Space));
            tail -= 1;
        }
        let trimmed = ils.at(lead..tail);
        if trimmed.is_empty() {
            return Ok(Doc::default());
        }

        let is_breakout = |inline: &Inline| {
            matches!(inline, Inline::Link(..))
                || (split_strong && matches!(inline, Inline::Strong(_)))
        };

        let mut docs = Vec::new();
        if outer_lead_space {
            docs.push(space());
        }

        let mut seg_start = 0;
        let mut prev_breakout = false;
        let mut index = 0;
        while index <= trimmed.len() {
            let at_end = index == trimmed.len();
            let at_breakout = !at_end && is_breakout(&trimmed[index]);
            if at_end || at_breakout {
                let seg = trimmed.at(seg_start..index);
                let mut s = 0;
                let mut lead_space = false;
                let mut lead_soft = false;
                while let Some(item) = seg.get(s) {
                    match item {
                        Inline::Space => {
                            lead_space = true;
                            s += 1;
                        }
                        Inline::SoftBreak => {
                            lead_soft = true;
                            s += 1;
                        }
                        _ => break,
                    }
                }
                let mut e = seg.len();
                let mut trail_space = false;
                let mut trail_soft = false;
                while e > s {
                    match seg.get(e - 1) {
                        Some(Inline::Space) => {
                            trail_space = true;
                            e -= 1;
                        }
                        Some(Inline::SoftBreak) => {
                            trail_soft = true;
                            e -= 1;
                        }
                        _ => break,
                    }
                }
                let body_slice = seg.at(s..e);
                if !body_slice.is_empty() {
                    if prev_breakout {
                        docs.push(if lead_space { space() } else { literal("\\ ") });
                    }
                    let inner_lead_esc = prev_breakout
                        && !lead_space
                        && !lead_soft
                        && starts(&body_slice[0])
                            .is_none_or(|c| !(c.is_whitespace() || "-:/>)]}.,;!?\"'".contains(c)));
                    let inner_trail_esc = at_breakout
                        && !trail_space
                        && !trail_soft
                        && ends(&body_slice[body_slice.len() - 1])
                            .is_none_or(|c| !(c.is_whitespace() || "-:/<([{\"'".contains(c)));
                    let mut inner = self.styled_inlines(Style::TextOnly, body_slice, depth)?;
                    if inner_lead_esc {
                        inner = literal("\\ ") + inner;
                    }
                    if inner_trail_esc {
                        inner += literal("\\ ");
                    }
                    docs.push(wrap(mark, inner, mark));
                    if at_breakout {
                        docs.push(if trail_space { space() } else { literal("\\ ") });
                    }
                } else if prev_breakout && at_breakout {
                    if lead_space || trail_space {
                        docs.push(space());
                    } else if lead_soft || trail_soft {
                        docs.push(literal("\\ "));
                    } else {
                        docs.push(literal("\\ "));
                        docs.push(wrap(mark, literal("\\ "), mark));
                        docs.push(literal("\\ "));
                    }
                }
                if at_breakout {
                    docs.push(self.inline(trimmed.at(index), depth + 1)?);
                    prev_breakout = true;
                    seg_start = index + 1;
                }
            }
            index += 1;
        }

        if outer_tail_space {
            docs.push(space());
        }
        Ok(hcat(docs))
    }

    fn link(&mut self, label: &[Inline], target: &Target, depth: usize) -> Result<Doc> {
        self.check_depth(depth)?;
        let plain = stringify(label);
        let (_, text, _) = split_edges(self.styled_inlines(Style::Unmarked, label, depth)?);
        let url = &target.url;
        if let Some(text) = super::uri::bare_link(label, url) {
            return Ok(literal(text));
        }
        if self.options.reference_links
            && !plain.is_empty()
            && self
                .link_urls
                .iter()
                .find(|(k, _)| k == plain.as_str())
                .is_none_or(|(_, old)| old == url.as_str())
        {
            if !self.link_urls.iter().any(|(k, _)| k == plain.as_str()) {
                self.link_urls.push((plain.into_string(), url.to_string()));
                let name = if text.render(None).contains(':') {
                    wrap("`", text.clone(), "`")
                } else {
                    text.clone()
                };
                self.links
                    .push(literal(".. _") + name + literal(crate::concat_slices(&[": ", url])));
            }
            return Ok(wrap("`", text, "`_"));
        }
        Ok(wrap("`", text, &crate::concat_slices(&[" <", url, ">`__"])))
    }

    fn image(
        &mut self,
        a: &Attr,
        label: &[Inline],
        target: &Target,
        link: Option<&str>,
        depth: usize,
    ) -> Result<Doc> {
        let image = Image {
            attr: a.clone(),
            url: target.url.to_string(),
            target: link.map(str::to_owned),
        };
        let slot = self.images.len();
        let (_, mut text, _) = split_edges(self.styled_inlines(Style::TextOnly, label, depth)?);
        let mut name = text.render(None);
        let generated = name.is_empty()
            || self
                .image_ids
                .iter()
                .find(|(k, _)| k == name.as_str())
                .is_some_and(|(_, old)| *old != image);
        if generated {
            self.image_number += 1;
            name = crate::concat_slices(&["image", &crate::usize_str(self.image_number)]);
            text = literal(name.as_str());
        }
        if generated || !self.image_ids.iter().any(|(k, _)| k == name.as_str()) {
            let definition = literal(crate::concat_slices(&[
                ".. |",
                &name,
                "| image:: ",
                &target.url,
            ]));
            let (options, open) = image_options(a, None, None, link);
            if slot == self.images.len() {
                self.last_image_open = open;
            }
            self.images.insert_at(slot, definition.above(vcat(options)));
            if let Some((_, slot)) = self.image_ids.iter_mut().find(|(k, _)| k == name.as_str()) {
                *slot = image;
            } else {
                self.image_ids.push((name, image));
            }
        }
        Ok(wrap("|", text, "|"))
    }
}

/// The classes of an image in text that give an `:align:` field.
const TEXT_ALIGNS: [&str; 3] = ["align-top", "align-middle", "align-bottom"];
/// The classes of an image in a figure that give an `:align:` field. An
/// image in text drops them.
const FIGURE_ALIGNS: [&str; 3] = ["align-left", "align-center", "align-right"];

/// The field lines of an image. In a figure, `figure` is the attribute of
/// the figure. The flag is `true` when the last line is `:name:`, a size or
/// `:target:`, which <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> writes with no line end.
pub(super) fn image_options(
    a: &Attr,
    figure: Option<&Attr>,
    alt: Option<Doc>,
    link: Option<&str>,
) -> (Vec<Doc>, bool) {
    let mut out = Vec::new();
    if let Some(f) = figure.filter(|a| !a.id.is_empty()) {
        out.push(literal(crate::concat_slices(&["   name: ", &f.id])));
    }
    if let Some(alt) = alt {
        out.push(literal("   :alt: ") + alt);
    }
    let (aligns, dropped, class_field) = if figure.is_some() {
        (&FIGURE_ALIGNS, &[][..], "   :figclass: ")
    } else {
        (&TEXT_ALIGNS, &FIGURE_ALIGNS[..], "   :class: ")
    };
    match a.classes.as_slice() {
        [] => {}
        [align] if aligns.contains(&align.as_str()) => {
            out.push(literal(crate::concat_slices(&[
                "   :align: ",
                weavon_core::shared::str_from(align, 6),
            ])));
        }
        [align] if dropped.contains(&align.as_str()) => {}
        classes => {
            out.push(literal(crate::concat_slices(&[
                class_field,
                &(classes.join(" ")),
            ])));
        }
    }
    let closed = out.len();
    if !a.id.is_empty() {
        out.push(literal(crate::concat_slices(&["   :name: ", &a.id])));
    }
    for name in ["width", "height"] {
        if let Some(value) = a.get(name) {
            let value = value
                .strip_suffix('%')
                .and_then(|v| v.parse::<f64>().ok())
                .map_or_else(|| value.into(), |p| format!("{p:?}%"));
            out.push(literal(crate::concat_slices(&["   :", name, ": ", &value])));
        }
    }
    if let Some(link) = link {
        out.push(literal(crate::concat_slices(&["   :target: ", link])));
    }
    let open = out.len() > closed;
    (out, open)
}

pub(super) fn is_tex(format: &Format) -> bool {
    format.0 == "tex" || format.0 == FormatId::Latex
}
