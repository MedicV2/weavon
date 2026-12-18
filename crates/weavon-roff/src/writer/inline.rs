use crate::CrateResult as Result;
use std::borrow::Cow;
use std::iter::Peekable;
use std::slice::Iter;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Block, Inline, MathType, QuoteType, Target, Text};
use weavon_core::shared::stringify;
use weavon_core::{LogMessage, WrapOption};
use weavon_layout::{Doc, after_break, cr, literal, space};

use super::{Format, Lead, Renderer, protect, render_parts};

#[derive(Clone, Copy)]
pub(super) struct Font(u8);

impl Font {
    pub(super) const ROMAN: Self = Self(0);
    pub(super) const BOLD: Self = Self(1);
    pub(super) const ITALIC: Self = Self(2);
    pub(super) const CODE: Self = Self(4);

    fn with(self, style: Self) -> Self {
        Self(self.0 | style.0)
    }

    fn name(self) -> &'static str {
        ["R", "B", "I", "BI", "CR", "CB", "CI", "CBI"][usize::from(self.0)]
    }

    fn switch(self) -> Doc {
        literal(weavon_data::concat3("\\f[", self.name(), "]"))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LineBreakMode {
    Normal,
    Space,
    Drop,
}

impl<'doc> Renderer<'_, 'doc> {
    pub(super) fn meta_inlines(&mut self, text: &'doc [Inline], level: usize) -> Result<Doc> {
        let mut parts = Vec::new();
        let mut text = text;
        if self.format == Format::Man
            && let [Inline::Space | Inline::SoftBreak, tail @ ..] = text
            && tail.iter().any(|next| !renders_empty(next, Format::Man))
        {
            parts.extend([after_break("\\"), literal(" ")]);
            text = tail;
        }
        self.inlines_mode(
            text,
            Font::ROMAN,
            level,
            false,
            false,
            LineBreakMode::Normal,
            &mut parts,
        )?;
        Ok(weavon_layout::hcat(parts))
    }

    pub(super) fn meta_string(&self, text: &str) -> Doc {
        let escaped = literal(self.escape(text).replace("\n.", "\n\\&."));
        if text.starts_with('.') {
            weavon_layout::hcat([after_break("\\&"), escaped])
        } else {
            escaped
        }
    }

    pub(super) fn escape<'t>(&self, text: &'t str) -> Cow<'t, str> {
        let Some(start) = text.find(|ch| self.escaped(ch).is_some()) else {
            return Cow::Borrowed(text);
        };
        let mut out = String::with_capacity(text.len());
        out.push_str(text.at(..start));
        for ch in text.at(start..).chars() {
            match self.escaped(ch) {
                Some(escaped) => out.push_str(escaped),
                None => out.push(ch),
            }
        }
        Cow::Owned(out)
    }

    fn escaped(&self, ch: char) -> Option<&'static str> {
        Some(match ch {
            '\\' => "\\(rs",
            '\'' => "\\(aq",
            '"' => "\\(dq",
            '‘' => "\\(oq",
            '’' => "\\(cq",
            '“' => "\\(lq",
            '”' => "\\(rq",
            '–' => "\\(en",
            '—' => "\\(em",
            '…' => "\\&...",
            '`' => "\\(ga",
            '~' => "\\(ti",
            '^' => "\\(ha",
            '\u{a0}' => "\\ ",
            '-' if self.format == Format::Man => "\\-",
            'ä' if self.options.prefer_ascii => "\\(:a",
            'é' if self.options.prefer_ascii => "\\('e",
            'ı' if self.options.prefer_ascii => "\\(.i",
            'å' if self.options.prefer_ascii => "\\(oa",
            'ö' if self.options.prefer_ascii => "\\(:o",
            'ü' if self.options.prefer_ascii => "\\(:u",
            'ß' if self.options.prefer_ascii => "\\(ss",
            'α' if self.options.prefer_ascii => "\\(*a",
            '@' => "\\(at",
            _ => return None,
        })
    }

    pub(super) fn paragraph(&mut self, text: &'doc [Inline], level: usize) -> Result<String> {
        self.render_inlines(text, Font::ROMAN, level, true)
    }

    pub(super) fn render_inlines(
        &mut self,
        text: &'doc [Inline],
        font: Font,
        level: usize,
        wrap: bool,
    ) -> Result<String> {
        self.render_inlines_mode(text, font, level, wrap, wrap, false, LineBreakMode::Normal)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the inlines, the font, the wrap and break modes are separate inputs"
    )]
    pub(super) fn render_inlines_mode(
        &mut self,
        text: &'doc [Inline],
        font: Font,
        level: usize,
        wrap: bool,
        line_start: bool,
        keep_edges: bool,
        breaks: LineBreakMode,
    ) -> Result<String> {
        let mut parts = Vec::new();
        self.inlines_mode(text, font, level, wrap, line_start, breaks, &mut parts)?;
        let parts = if keep_edges {
            parts.into_iter().map(weavon_layout::nowrap).collect()
        } else {
            parts
        };
        Ok(render_parts(parts, if wrap { self.width() } else { None }))
    }

    fn inlines(
        &mut self,
        text: &'doc [Inline],
        font: Font,
        level: usize,
        wrap: bool,
        out: &mut Vec<Doc>,
    ) -> Result<()> {
        self.inlines_mode(text, font, level, wrap, wrap, LineBreakMode::Normal, out)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the inlines, the font, the wrap and break modes and the output are separate inputs"
    )]
    fn inlines_mode(
        &mut self,
        text: &'doc [Inline],
        font: Font,
        level: usize,
        wrap: bool,
        line_start: bool,
        breaks: LineBreakMode,
        out: &mut Vec<Doc>,
    ) -> Result<()> {
        self.check_depth(level)?;
        let mut after_link = false;
        let mut after_display = false;
        let mut terminal: Option<&str> = None;
        let mut iter = text.iter().peekable();
        while let Some(inline) = iter.next() {
            let suffix = after_link;
            let display = after_display;
            after_link = false;
            after_display = false;
            match inline {
                Inline::Str(text) => {
                    if display {
                        out.push(space());
                    }
                    if self.format == Format::Ms && suffix {
                        out.push(literal("\\&"));
                    }
                    if text.starts_with('.') && !(self.format == Format::Ms && suffix) {
                        out.push(after_break("\\&"));
                    }
                    let escaped = if self.small_caps {
                        Cow::Owned(self.small_caps_text(text))
                    } else {
                        self.escape(text)
                    };
                    out.push(literal(escaped));
                    terminal = Some(text);
                    continue;
                }
                Inline::Space | Inline::SoftBreak => {
                    if suffix {
                        out.push(literal(if self.format == Format::Man {
                            "\\ "
                        } else {
                            "\\& "
                        }));
                    } else if display {
                        if self.format == Format::Man {
                            out.push(literal(" "));
                        }
                    } else if self.format == Format::Ms
                        && self.options.wrap_text == WrapOption::WrapPreserve
                        && matches!(inline, Inline::SoftBreak)
                        || wrap && !self.csl_entry && terminal.is_some_and(sentence)
                    {
                        out.push(cr());
                    } else if self.format == Format::Man
                        && line_start
                        && out.is_empty()
                        && iter.clone().any(|next| !renders_empty(next, Format::Man))
                    {
                        out.push(literal("\\ "));
                    } else if self.format == Format::Man
                        && matches!(
                            iter.peek(),
                            Some(next)
                                if matches!(next, Inline::Space | Inline::SoftBreak)
                                    || renders_empty(next, Format::Man)
                        )
                        && iter.clone().any(|next| !renders_empty(next, Format::Man))
                    {
                        out.push(literal(" "));
                    } else {
                        out.push(space());
                    }
                }
                Inline::LineBreak => match breaks {
                    LineBreakMode::Drop => {}
                    LineBreakMode::Space => out.push(literal(" ")),
                    LineBreakMode::Normal => {
                        if self.format == Format::Man && !line_start && out.is_empty() {
                            out.extend([literal("\n"), literal(self.hard_break()), cr()]);
                        } else {
                            out.extend([cr(), literal(self.hard_break()), cr()]);
                        }
                    }
                },
                Inline::Emph(value) | Inline::Underline(value) => {
                    self.with_font(value, font, Font::ITALIC, level, wrap, out)?;
                }
                Inline::Strong(value) => {
                    self.with_font(value, font, Font::BOLD, level, wrap, out)?
                }
                Inline::Code(b) => {
                    let (attr, value) = &**b;
                    let code = (self.format == Format::Ms)
                        .then(|| self.highlighted(attr, value))
                        .flatten()
                        .map_or_else(|| self.escape(value), Cow::Owned);
                    out.extend([font.with(Font::CODE).switch(), literal(code), font.switch()]);
                }
                Inline::SmallCaps(value) if self.format == Format::Ms => {
                    let was_small_caps = std::mem::replace(&mut self.small_caps, true);
                    let result = self.inlines(value, font, level + 1, wrap, out);
                    self.small_caps = was_small_caps;
                    result?;
                }
                Inline::SmallCaps(value) => {
                    self.inlines(value, font, level + 1, wrap, out)?;
                }
                Inline::Span(b) => {
                    let (_, value) = &**b;
                    self.inlines(value, font, level + 1, wrap, out)?;
                }
                Inline::Cite(b) => {
                    let (_, value) = &**b;
                    self.inlines(value, font, level + 1, wrap, out)?;
                }
                Inline::Quoted(quote, value) => {
                    let (open, close) = if *quote == QuoteType::SingleQuote {
                        ("`", "'")
                    } else {
                        ("\\(lq", "\\(rq")
                    };
                    out.push(literal(open));
                    self.inlines(value, font, level + 1, wrap, out)?;
                    out.push(literal(close));
                }
                Inline::Strikeout(value) => {
                    let (open, close) = if self.format == Format::Man {
                        ("[STRIKEOUT:", "]")
                    } else {
                        ("\\m[strikecolor]", "\\m[]")
                    };
                    out.push(literal(open));
                    self.inlines(value, font, level + 1, wrap, out)?;
                    out.push(literal(close));
                }
                Inline::Superscript(value) | Inline::Subscript(value) => {
                    let (open, close) =
                        script(self.format, matches!(inline, Inline::Superscript(_)));
                    out.push(literal(open));
                    self.inlines(value, font, level + 1, wrap, out)?;
                    out.push(literal(close));
                }
                Inline::Math(kind, tex) => after_display = self.math(*kind, tex, font, out)?,
                Inline::RawInline(b) => {
                    let (format, value) = &**b;
                    if format == self.format.name() {
                        out.push(literal(value));
                    }
                }
                Inline::Link(b) => after_link = self.link(b, font, level, wrap, out)?,
                Inline::Image(b) => self.image(b, font, level, &mut iter, out)?,
                Inline::Note(blocks) => self.note(blocks, level, &mut iter, out)?,
            }
            if suffix
                && !matches!(inline, Inline::Space | Inline::SoftBreak | Inline::Str(_))
                && self.format == Format::Ms
                && !after_link
            {
                out.push(literal("\\&"));
            }
            terminal = None;
        }
        if after_link && self.format == Format::Ms {
            out.push(literal("\\&"));
        }
        Ok(())
    }

    fn math(&mut self, kind: MathType, tex: &Text, font: Font, out: &mut Vec<Doc>) -> Result<bool> {
        if self.format == Format::Ms {
            match weavon_math::to_eqn(kind, tex, self.limit) {
                Ok(eq) if kind == MathType::DisplayMath => {
                    out.extend([
                        cr(),
                        literal(weavon_data::concat3(".EQ\n", &eq, "\n.EN")),
                        cr(),
                    ]);
                    return Ok(true);
                }
                Ok(eq) => {
                    self.inline_math = true;
                    out.push(literal(weavon_data::concat3("@", &eq, "@")));
                }
                Err(err) => {
                    self.ctx.report(LogMessage::CouldNotConvertTexMath(
                        tex.clone(),
                        err.detail(tex).into(),
                    ));
                    if kind == MathType::DisplayMath {
                        let tex = self
                            .escape(&weavon_data::concat3("$$", tex, "$$"))
                            .into_owned();
                        out.extend([
                            cr(),
                            literal(weavon_data::concat3(".RS 3\n", &tex, "\n.RE")),
                        ]);
                    } else {
                        out.push(literal(self.escape(&weavon_data::concat3("$", tex, "$"))));
                    }
                }
            }
        } else {
            let eq = match weavon_math::to_inlines(kind, tex, self.limit) {
                Ok(eq) => simple_math(self, &eq, font),
                Err(err) => {
                    self.ctx.report(LogMessage::CouldNotConvertTexMath(
                        tex.clone(),
                        err.detail(tex).into(),
                    ));
                    let delimiter = if kind == MathType::DisplayMath {
                        "$$"
                    } else {
                        "$"
                    };
                    self.escape(&weavon_data::concat3(delimiter, tex, delimiter))
                        .into_owned()
                }
            };
            if kind == MathType::DisplayMath {
                let start = if eq.starts_with('.') {
                    ".RS\n\\&"
                } else {
                    ".RS\n"
                };
                out.extend([cr(), literal(weavon_data::concat3(start, &eq, "\n.RE"))]);
                return Ok(true);
            } else {
                if eq.starts_with('.') {
                    out.push(after_break("\\&"));
                }
                out.push(literal(eq));
            }
        }
        Ok(false)
    }

    fn link(
        &mut self,
        link: &'doc (Attr, Vec<Inline>, Target),
        font: Font,
        level: usize,
        wrap: bool,
        out: &mut Vec<Doc>,
    ) -> Result<bool> {
        let (_, label, Target { url, .. }) = link;
        if self.format == Format::Man && super::uri::is_uri(url) {
            let (start, end, target) = man_link(url);
            let mut request = weavon_data::concat3("\\c\n", &start, "\n");
            if stringify(label) != target && !label.is_empty() {
                request.push_str(&self.render_inlines(label, font, level + 1, false)?);
                request.push('\n');
            }
            request.push_str(end);
            request.push_str(" \\c");
            out.extend([literal(request), cr()]);
            return Ok(true);
        } else if self.pdf {
            let (kind, target) = url
                .strip_prefix('#')
                .map_or(("W", url.as_str()), |id| ("L", id));
            let target = target.replace('@', "%40");
            let label = self.render_inlines(label, font, level + 1, false)?;
            out.extend([
                literal(weavon_data::concat_slices(&[
                    "\\c\n.pdfhref ",
                    kind,
                    " -D \"",
                    &target,
                    "\" -A \"\\c\" \\\n -- \"",
                    &label,
                    "\"",
                ])),
                cr(),
            ]);
            return Ok(true);
        } else {
            self.inlines(label, font, level + 1, wrap, out)?;
        }
        Ok(false)
    }

    fn image(
        &mut self,
        image: &'doc (Attr, Vec<Inline>, Target),
        font: Font,
        level: usize,
        iter: &mut Peekable<Iter<'doc, Inline>>,
        out: &mut Vec<Doc>,
    ) -> Result<()> {
        let (attr, label, Target { url: src, .. }) = image;
        let mut text = self.render_inlines(label, font, level + 1, false)?;
        if self.format == Format::Man {
            if text.is_empty() {
                text = "image".into();
            }
            let image = if super::uri::is_uri(src) {
                let (start, end, _) = man_link(src);
                weavon_data::concat_slices(&[
                    "[IMAGE: \\c\n",
                    &start,
                    "\n",
                    &text,
                    "\n",
                    end,
                    " \\c\n]",
                ])
            } else {
                weavon_data::concat3("[IMAGE: ", &text, "]")
            };
            out.push(literal(image));
        } else {
            let width = attr
                .get("width")
                .and_then(|width| image_points(width, self.options.dpi))
                .map_or_else(String::new, |pts| format!(" \"{pts:.0}p\""));
            out.extend([
                cr(),
                literal(weavon_data::concat_slices(&[
                    "[IMAGE: ",
                    &text,
                    "] \\\" \"",
                    &self.escape(src),
                    "\"",
                    &width,
                ])),
                cr(),
            ]);
            if iter
                .peek()
                .is_some_and(|item| matches!(item, Inline::SoftBreak | Inline::Space))
            {
                iter.next();
            }
        }
        Ok(())
    }

    fn note(
        &mut self,
        blocks: &'doc [Block],
        level: usize,
        iter: &mut Peekable<Iter<'doc, Inline>>,
        out: &mut Vec<Doc>,
    ) -> Result<()> {
        if self.format == Format::Man {
            self.notes.push(blocks);
            out.push(literal(weavon_data::wrap_u64(
                "[",
                (self.notes.len()) as u64,
                "]",
            )));
        } else {
            out.push(literal("\\**"));
            if let Some(Inline::Str(val)) = iter.peek()
                && val
                    .chars()
                    .all(|ch| matches!(ch, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']'))
            {
                out.push(literal(self.escape(val)));
                iter.next();
            }
            let mut note = String::new();
            self.blocks(blocks, &mut note, Lead::Bare, level + 1)?;
            super::line(&mut note, ".FE");
            out.extend([cr(), literal(weavon_data::concat2(".FS\n", &note)), cr()]);
            if iter
                .peek()
                .is_some_and(|item| matches!(item, Inline::SoftBreak | Inline::Space))
            {
                iter.next();
            }
        }
        Ok(())
    }

    fn with_font(
        &mut self,
        content: &'doc [Inline],
        enclosing: Font,
        style: Font,
        level: usize,
        wrap: bool,
        out: &mut Vec<Doc>,
    ) -> Result<()> {
        let font = enclosing.with(style);
        if font.0 != enclosing.0 {
            out.push(font.switch());
        }
        self.inlines(content, font, level + 1, wrap, out)?;
        if font.0 != enclosing.0 {
            out.push(enclosing.switch());
        }
        Ok(())
    }

    fn small_caps_text(&self, text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while !rest.is_empty() {
            let lower = rest.starts_with(char::is_lowercase);
            let end = rest
                .find(|ch: char| ch.is_lowercase() != lower)
                .unwrap_or(rest.len());
            let (run, tail) = rest.split_at(end);
            if lower {
                out.push_str("\\s-2");
                out.push_str(&self.escape(&run.to_uppercase()));
                out.push_str("\\s0");
            } else {
                out.push_str(&self.escape(run));
            }
            rest = tail;
        }
        out
    }

    pub(super) fn plain_code(&self, input: &str) -> String {
        input
            .split('\n')
            .map(|line| protect(&self.escape(line)))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn sentence(text: &str) -> bool {
    let text = text.trim_end_matches(['"', '\'', '”', '’', ')', ']']);
    text.ends_with(['.', '?', '!', '…'])
        && !(text.len() == 2 && text.as_bytes()[0].is_ascii_uppercase())
        && !weavon_ast::is_name!(
            text,
            "Mr." | "Mrs." | "Dr." | "Ms." | "e.g." | "i.e." | "vs."
        )
}

fn renders_empty(inline: &Inline, format: Format) -> bool {
    match inline {
        Inline::RawInline(b) => b.0 != format.name() || b.1.is_empty(),
        Inline::Span(b) => b.1.iter().all(|i| renders_empty(i, format)),
        Inline::Cite(b) => b.1.iter().all(|i| renders_empty(i, format)),
        Inline::Str(s) => s.is_empty(),
        _ => false,
    }
}

fn script(format: Format, sup: bool) -> (&'static str, &'static str) {
    match (format, sup) {
        (Format::Man, true) => ("^", "^"),
        (Format::Man, false) => ("~", "~"),
        (Format::Ms, true) => ("\\*{", "\\*}"),
        (Format::Ms, false) => ("\\*<", "\\*>"),
    }
}

fn simple_math(renderer: &Renderer<'_, '_>, inlines: &[Inline], font: Font) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Emph(contents) | Inline::Strong(contents) => {
                let style = if matches!(inline, Inline::Emph(_)) {
                    Font::ITALIC
                } else {
                    Font::BOLD
                };
                let next = font.with(style);
                out.push_str(&weavon_data::concat3("\\f[", next.name(), "]"));
                out.push_str(&simple_math(renderer, contents, next));
                out.push_str(&weavon_data::concat3("\\f[", font.name(), "]"));
            }
            Inline::Subscript(contents) | Inline::Superscript(contents) => {
                let (open, close) =
                    script(renderer.format, matches!(inline, Inline::Superscript(_)));
                out.push_str(open);
                out.push_str(&simple_math(renderer, contents, font));
                out.push_str(close);
            }
            Inline::Code(b) => {
                let next = font.with(Font::CODE);
                out.push_str(&weavon_data::concat3("\\f[", next.name(), "]"));
                out.push_str(&renderer.escape(&b.1));
                out.push_str(&weavon_data::concat3("\\f[", font.name(), "]"));
            }
            Inline::Space => out.push(' '),
            Inline::Str(text) => out.push_str(&renderer.escape(text)),
            _ => {}
        }
    }
    out
}

fn image_points(width: &str, dpi: i64) -> Option<f64> {
    let end = width
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(width.len());
    let (number, unit) = width.split_at(end);
    let number: f64 = number.parse().ok()?;
    let scale = weavon_ast::match_name! { unit.trim_start(),
        "" | "px" => 72.0 / dpi.max(1) as f64,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        "in" | "inch" => 72.0,
        "pt" => 1.0,
        "pc" => 12.0,
        "em" => 12.0,
        "%" => 0.0,
        _ => return None,
    };
    let points = number * scale;
    points.is_finite().then_some(points)
}

/// Returns the start request with its target, the end request and the
/// target of a man link. An e-mail address uses `.MT`, and an empty target
/// leaves no space after the request name.
fn man_link(url: &str) -> (String, &'static str, &str) {
    let (start, end, target) = match url.strip_prefix("mailto:") {
        Some(address) => (".MT", ".ME", address),
        None => (".UR", ".UE", url),
    };
    let start = if target.is_empty() {
        start.to_owned()
    } else {
        weavon_data::concat3(start, " ", target)
    };
    (start, end, target)
}
