use crate::CrateResult as Result;
use std::borrow::Cow;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Block, Format as RawFormat, Inline, MathType, QuoteType, Target, Text};
use weavon_core::FormatId;
use weavon_core::WrapOption;
use weavon_core::shared::stringify;
use weavon_layout as layout;
use weavon_layout::{Doc, literal};
use weavon_markdown_writer::{autolink_label, escape_uri};

use super::vimdoc::{dimension_pixels, vim_help, vim_url};
use super::{Note, State};
use crate::Format;

impl<'a, 'd> State<'a, 'd> {
    pub(super) fn inlines(&mut self, xs: &'d [Inline]) -> Result<Doc> {
        Ok(self.inlines_and_tag_next(xs)?.0)
    }

    fn inlines_and_tag_next(&mut self, xs: &'d [Inline]) -> Result<(Doc, bool)> {
        let mut out = Doc::default();
        let mut index = 0;
        let mut tag_next = false;
        while let Some(x) = xs.get(index) {
            let start = index;
            index += 1;
            if self.format == Format::Muse {
                let tag_before = if is_empty_str(x) {
                    tag_next
                } else {
                    std::mem::take(&mut tag_next)
                };
                if start == 0 && !self.in_inline && matches!(x, Inline::Space | Inline::SoftBreak) {
                    out += literal("<verbatim></verbatim>");
                }
                if let Some((parts, end)) = self.muse_emphasis_run(xs, start)? {
                    index = end;
                    let prev_inline = std::mem::replace(&mut self.in_inline, true);
                    let mut body = Doc::default();
                    for part in &parts {
                        body += match part {
                            MusePart::Inlines(part) => self.inlines(part)?,
                            MusePart::Math(text) => literal(text.clone()),
                        };
                    }
                    self.in_inline = prev_inline;
                    let next = xs.at(end..).iter().find(|x| !is_empty_str(x));
                    let tag = tag_before || self.muse_next_tag(next)? || muse_loose(&parts);
                    let (open, close) = match (!matches!(x, Inline::Strong(_)), tag) {
                        (true, true) => ("<em>", "</em>"),
                        (true, false) => ("*", "*"),
                        (false, true) => ("<strong>", "</strong>"),
                        (false, false) => ("**", "**"),
                    };
                    tag_next = !tag;
                    out += literal(open) + body + literal(close);
                    continue;
                }
                if let Inline::Math(kind, tex) = x {
                    // Math written as one emphasis joined the emphasis run
                    // above. Other math reads like a word next to emphasis.
                    let rendered = self.muse_math(*kind, tex)?;
                    tag_next = rendered.ends_with(char::is_alphanumeric);
                    out += literal(rendered);
                    continue;
                }
                if let Inline::Underline(ys) = x {
                    let prev_inline = std::mem::replace(&mut self.in_inline, true);
                    let inner = self.inlines_and_tag_next(ys);
                    self.in_inline = prev_inline;
                    let (body, tag) = inner?;
                    tag_next = tag;
                    out += literal("_") + body + literal("_");
                    continue;
                }
                if let Inline::Str(text) = x
                    && !text.is_empty()
                {
                    tag_next = text.ends_with(char::is_alphanumeric) && !muse_verbatim(text);
                }
                if matches!(x, Inline::Str(text) if text.strip_prefix('>').is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace)))
                    && (start == 0
                        || matches!(xs.get(start - 1), Some(Inline::LineBreak))
                        || self.options.wrap_text == WrapOption::WrapPreserve
                            && matches!(xs.get(start - 1), Some(Inline::SoftBreak)))
                {
                    out += literal("<verbatim></verbatim>");
                }
                // A line that starts like a rule, or like a list marker inside
                // a list item or definition, is escaped as Pandoc does.
                if let Inline::Str(text) = x
                    && !self.muse_line_block
                    && xs[..start]
                        .iter()
                        .rev()
                        .find(|x| !is_empty_str(x))
                        .map_or(!self.in_inline, |x| matches!(x, Inline::LineBreak))
                    && xs[index..]
                        .iter()
                        .find(|x| !is_empty_str(x))
                        .is_none_or(|x| matches!(x, Inline::Space | Inline::LineBreak))
                    && (muse_rule(text) || !self.list.is_empty() && muse_list_marker(text))
                {
                    out += literal("<verbatim></verbatim>");
                }
                if let Inline::Code(b) = x {
                    let mut text = b.1.to_string();
                    while let Some(Inline::Code(next)) = xs.get(index) {
                        text.push_str(&next.1);
                        index += 1;
                    }
                    // Like emphasis, code next to a word takes a tag.
                    let next = xs.at(index..).iter().find(|x| !is_empty_str(x));
                    out += literal(if tag_before || muse_emph_tag(next) {
                        weavon_data::concat3("<code>", &text, "</code>")
                    } else {
                        muse_code(&text)
                    });
                    continue;
                }
                if matches!(x, Inline::Space | Inline::SoftBreak)
                    && matches!(xs.get(index), Some(Inline::Note(_)))
                {
                    out += literal(" ");
                    continue;
                }
            }
            out += self.inline(x)?;
        }
        Ok((out, tag_next))
    }

    pub(super) fn inline(&mut self, x: &'d Inline) -> Result<Doc> {
        use Format::*;
        let f = self.format;
        let doc = match x {
            Inline::Str(s) => literal(escape(f, s)),
            Inline::Space => {
                if matches!(f, T2t | Textile) {
                    literal(" ")
                } else {
                    layout::space()
                }
            }
            Inline::SoftBreak => {
                if f == Textile {
                    literal(" ")
                } else if self.options.wrap_text == WrapOption::WrapPreserve {
                    layout::cr()
                } else if f == T2t {
                    literal(" ")
                } else {
                    layout::space()
                }
            }
            Inline::LineBreak => match f {
                Muse if self.muse_single_line => literal("<br>"),
                Muse => literal("<br>") + layout::cr(),
                T2t => literal("\\\\\n"),
                Textile | Vimdoc => literal("\n"),
                _ => layout::cr(),
            },
            Inline::Emph(xs) => self.enclose(
                xs,
                match f {
                    Textile => ("_", "_"),
                    Muse => ("*", "*"),
                    T2t => ("//", "//"),
                    Haddock => ("/", "/"),
                    _ => ("", ""),
                },
            )?,
            Inline::Strong(xs) => self.enclose(
                xs,
                match f {
                    Textile => ("*", "*"),
                    Muse | T2t => ("**", "**"),
                    Haddock => ("__", "__"),
                    _ => ("", ""),
                },
            )?,
            Inline::Underline(xs) => self.enclose(
                xs,
                match f {
                    Textile => ("+", "+"),
                    T2t => ("__", "__"),
                    Muse => ("_", "_"),
                    Haddock => ("/", "/"),
                    _ => ("", ""),
                },
            )?,
            Inline::Strikeout(xs) => self.enclose(
                xs,
                match f {
                    Textile => ("-", "-"),
                    Muse => ("<del>", "</del>"),
                    T2t => ("--", "--"),
                    Haddock => ("~~", "~~"),
                    _ => ("", ""),
                },
            )?,
            Inline::Superscript(xs) => self.enclose(
                xs,
                match f {
                    Textile => ("[^", "^]"),
                    Muse | T2t => ("<sup>", "</sup>"),
                    _ => ("", ""),
                },
            )?,
            Inline::Subscript(xs) => self.enclose(
                xs,
                match f {
                    Textile => ("[~", "~]"),
                    Muse | T2t => ("<sub>", "</sub>"),
                    _ => ("", ""),
                },
            )?,
            Inline::SmallCaps(xs) => {
                self.enclose(xs, if f == Muse { ("*", "*") } else { ("", "") })?
            }
            Inline::Quoted(kind, xs) => {
                let quotes = match (f, kind) {
                    (Muse | T2t | Haddock, QuoteType::SingleQuote) => ("‘", "’"),
                    (Muse | T2t | Haddock, QuoteType::DoubleQuote) => ("“", "”"),
                    (_, QuoteType::SingleQuote) => ("'", "'"),
                    (_, QuoteType::DoubleQuote) => ("\"", "\""),
                };
                self.enclose(xs, quotes)?
            }
            Inline::Code(b) => {
                let (attr, s) = &**b;
                literal(code_markup(f, attr, s))
            }
            Inline::Math(kind, s) if f == Muse => self.math(*kind, s)?,
            Inline::Math(kind, s) => literal(math_markup(f, *kind, s)),
            Inline::RawInline(b) => {
                let (format, s) = &**b;
                raw_inline(f, format, s)
            }
            Inline::Link(b) => {
                let (attr, xs, target) = &**b;
                self.link(attr, xs, target)?
            }
            Inline::Image(b) => {
                let (attr, xs, target) = &**b;
                self.image(attr, xs, target)?
            }
            Inline::Note(blocks) => self.note(blocks)?,
            Inline::Span(b) if f == Textile && b.0.has_class("underline") => {
                let (_, xs) = &**b;
                self.enclose(xs, ("+", "+"))?
            }
            Inline::Span(b) if f == Muse => {
                let (attr, xs) = &**b;
                let mut span = Doc::default();
                if !attr.id.is_empty() {
                    span += literal(weavon_data::concat2("#", &(attr.id)));
                    if !xs.is_empty() {
                        span += literal(" ");
                    }
                }
                if attr.id.is_empty() || !xs.is_empty() {
                    let open = attr.classes.first().map_or_else(
                        || "<class>".into(),
                        |class| weavon_data::concat3("<class name=\"", class, "\">"),
                    );
                    span += literal(open) + self.inlines(xs)? + literal("</class>");
                }
                span
            }
            Inline::Span(b) if f == Haddock && !b.0.id.is_empty() && b.1.is_empty() => {
                let (attr, _) = &**b;
                literal(weavon_data::concat3("#", &(attr.id), "#"))
            }
            Inline::Span(b) => {
                let (_, xs) = &**b;
                self.inlines(xs)?
            }
            Inline::Cite(b) => {
                let (_, xs) = &**b;
                self.inlines(xs)?
            }
        };
        Ok(doc)
    }

    fn note(&mut self, blocks: &'d [Block]) -> Result<Doc> {
        use Format::*;
        let f = self.format;
        Ok(if f == T2t {
            let body = layout::chomp(self.blocks(blocks)?);
            // White space at either end of a txt2tags note is dropped.
            let text = self.render_unwrapped(&body)?;
            let trimmed = text.trim_matches(char::is_whitespace);
            let body = if trimmed.len() == text.len() {
                body
            } else {
                literal(trimmed.to_owned())
            };
            literal("(") + body + literal(")")
        } else {
            self.notes.push(Note {
                blocks,
                compact: f == Textile && !self.list.is_empty(),
            });
            let n = self.notes.len();
            match f {
                Haddock => literal(weavon_data::wrap_u64("<#notes [", (n) as u64, "]>")),
                // The space before a Vimdoc reference merges with a space
                // before it and goes away at the start of a line.
                Vimdoc => {
                    layout::space() + literal(weavon_data::wrap_u64("|footnote", (n) as u64, "|"))
                }
                _ => literal(weavon_data::wrap_u64("[", (n) as u64, "]")),
            }
        })
    }

    fn enclose(&mut self, xs: &'d [Inline], (before, after): (&str, &str)) -> Result<Doc> {
        let prev = std::mem::replace(&mut self.in_inline, true);
        let body = self.inlines(xs);
        self.in_inline = prev;
        Ok(literal(before) + body? + literal(after))
    }

    fn math(&mut self, kind: MathType, tex: &str) -> Result<Doc> {
        use weavon_archive::xml::{XmlLimits, XmlNode, XmlOptions, parse_fragment};
        let mut options = self.options.clone();
        options.template = None;
        options.wrap_text = WrapOption::WrapNone;
        options.html_math_method = weavon_core::HtmlMathMethod::PlainMath;
        let html = weavon_html::render_blocks(
            &[Block::Plain(vec![Inline::Math(
                kind,
                weavon_core::shared::text_from(tex),
            )])],
            &options,
            self.context,
        )?;
        let xml = parse_fragment(
            &html,
            &XmlLimits::from_conversion_limits(&self.context.conversion_limits()),
            XmlOptions {
                html_entities: true,
                ..Default::default()
            },
        );
        let Ok(xml) = xml else {
            return Ok(literal(tex));
        };
        let mut out = Doc::default();
        let mut pending = xml
            .nodes
            .iter()
            .rev()
            .map(|node| (Some(node), ""))
            .collect::<Vec<_>>();
        while let Some((node, close)) = pending.pop() {
            match node {
                None if close == "*"
                    && matches!(pending.last(), Some((Some(XmlNode::Element(next)), _))
                    if matches!(next.name.local.as_str(), "em" | "i")) =>
                {
                    let next_emphasis = pending.pop();
                    if let Some((Some(XmlNode::Element(next)), _)) = next_emphasis {
                        pending.push((None, "*"));
                        pending.extend(next.children.iter().rev().map(|node| (Some(node), "")));
                    }
                }
                None => out += literal(close),
                Some(XmlNode::Text(text)) => {
                    if self.format == Format::Muse && text.contains(['=', '*', '[', ']']) {
                        out += literal(weavon_data::concat3("<verbatim>", text, "</verbatim>"));
                    } else {
                        out += literal(text);
                    }
                }
                Some(XmlNode::Element(element)) => {
                    let (start, close) = match (self.format, element.name.local.as_str()) {
                        (Format::Muse, "em" | "i") => ("*", "*"),
                        (_, "strong" | "b") => ("**", "**"),
                        (_, "sub") => ("<sub>", "</sub>"),
                        (_, "sup") => ("<sup>", "</sup>"),
                        _ => ("", ""),
                    };
                    out += literal(start);
                    pending.push((None, close));
                    pending.extend(element.children.iter().rev().map(|node| (Some(node), "")));
                }
            }
        }
        Ok(out)
    }

    fn link(&mut self, attr: &Attr, xs: &'d [Inline], target: &Target) -> Result<Doc> {
        let url = &target.url;
        let plain = stringify(xs);
        let auto = plain == *url || url.strip_prefix("mailto:") == Some(plain.as_str());
        let label = if self.format == Format::Haddock {
            literal(escape(Format::Haddock, &plain))
        } else if self.format == Format::Muse {
            let mut label = Doc::default();
            for x in xs {
                if let Inline::Str(text) = x
                    && text.contains(['[', ']'])
                {
                    label += literal(weavon_data::concat3("<verbatim>", text, "</verbatim>"));
                } else {
                    label += self.inline(x)?;
                }
            }
            label
        } else {
            self.inlines(xs)?
        };
        Ok(match self.format {
            Format::Textile => {
                let label = if plain == *url { literal("$") } else { label };
                let classes = if attr.classes.is_empty() || plain == *url && attr.classes == ["uri"]
                {
                    String::new()
                } else {
                    weavon_data::concat3("(", &(attr.classes.join(" ")), ")")
                };
                layout::nowrap(
                    literal(weavon_data::concat2("\"", &classes))
                        + label
                        + literal(weavon_data::concat2("\":", url)),
                )
            }
            Format::Muse if auto && !url.starts_with("mailto:") || xs.is_empty() => {
                literal(weavon_data::concat3("[[", url, "]]"))
            }
            Format::Muse => literal(weavon_data::concat3("[[", url, "][")) + label + literal("]]"),
            Format::T2t if auto && url.starts_with("mailto:") => {
                literal(weavon_data::concat3("<", &plain, ">"))
            }
            Format::T2t if auto => literal(&plain),
            Format::T2t => {
                let url = url.strip_prefix('/').unwrap_or(url);
                layout::nowrap(literal("[") + label + literal(weavon_data::concat3(" ", url, "]")))
            }
            Format::Haddock
                if matches!(xs, [Inline::Str(text)] if escape_uri(text) == *url)
                    && autolink_label(url).is_some() =>
            {
                literal(weavon_data::concat3("<", url, ">"))
            }
            Format::Haddock => {
                layout::nowrap(literal(weavon_data::concat3("<", url, " ")) + label + literal(">"))
            }
            Format::Vimdoc => {
                // Only a URL with a known scheme reads as an autolink, and
                // only when the label is the bare URL text.
                let auto = auto
                    && matches!(xs, [Inline::Str(_)])
                    && url
                        .split_once(':')
                        .is_some_and(|(scheme, _)| weavon_core::shared::is_uri_scheme(scheme));
                if let Some(tag) = vim_url(url) {
                    let help = literal(weavon_data::concat3("|", &tag, "|"));
                    if auto || xs.is_empty() {
                        help
                    } else {
                        label + layout::space() + help
                    }
                } else if auto || xs.is_empty() {
                    literal(url.strip_prefix("mailto:").unwrap_or(url))
                } else {
                    label + layout::space() + literal(url.strip_prefix("mailto:").unwrap_or(url))
                }
            }
            Format::Opml => label,
        })
    }

    fn image(&mut self, attr: &Attr, xs: &'d [Inline], target: &Target) -> Result<Doc> {
        let url = &target.url;
        let alt = if self.format == Format::Haddock {
            stringify(xs).into_string()
        } else {
            let doc = self.inlines(xs)?;
            self.render_unwrapped(&doc)?
        };
        let title: &str =
            if target.title.is_empty() || self.format == Format::Haddock && !alt.is_empty() {
                &alt
            } else {
                &target.title
            };
        let dimension = |name| {
            attr.get(name)
                .and_then(weavon_html::shared::Dimension::parse)
        };
        Ok(literal(match self.format {
            Format::Textile => {
                let (width, height) = (dimension("width"), dimension("height"));
                let style = if width.is_none() && height.is_none() {
                    String::new()
                } else {
                    let css = |value: Option<weavon_html::shared::Dimension>| {
                        value.map_or_else(
                            || "auto".into(),
                            |value| {
                                dimension_pixels(&value, self.options.dpi).map_or_else(
                                    || value.css(),
                                    |pixels| weavon_data::concat2(&pixels, "px"),
                                )
                            },
                        )
                    };
                    weavon_data::concat5("{width:", &css(width), ";height:", &css(height), ";}")
                };
                if title.is_empty() {
                    weavon_data::concat4("!", &style, url, "!")
                } else {
                    weavon_data::concat_slices(&["!", &style, url, "(", title, ")!"])
                }
            }
            Format::Muse => {
                if title.is_empty() {
                    weavon_data::concat3("[[", url, "]]")
                } else {
                    weavon_data::concat5("[[", url, "][", title, "]]")
                }
            }
            Format::T2t => {
                let pixels = |name| {
                    dimension(name).and_then(|value| dimension_pixels(&value, self.options.dpi))
                };
                let size = match (pixels("width"), pixels("height")) {
                    (width, Some(height)) => {
                        weavon_data::concat4("?", width.as_deref().unwrap_or("0"), "x", &height)
                    }
                    (Some(width), None) => weavon_data::concat2("?", &width),
                    (None, None) => String::new(),
                };
                if title.is_empty() {
                    weavon_data::concat4("[", url, &size, "]")
                } else {
                    weavon_data::concat_slices(&["[", url, &size, "|", title, "]"])
                }
            }
            Format::Haddock => {
                if title.is_empty() {
                    weavon_data::concat3("<<", url, ">>")
                } else {
                    weavon_data::concat5("<<", url, " ", title, ">>")
                }
            }
            _ => String::new(),
        }))
    }
}

fn code_markup(f: Format, attr: &Attr, s: &str) -> String {
    use Format::*;
    match f {
        Vimdoc if vim_help(s).is_some() => {
            weavon_data::concat3("|", vim_help(s).unwrap_or(""), "|")
        }
        Textile => weavon_data::concat3("@", s, "@"),
        Muse => muse_code(s),
        T2t => weavon_data::concat3("``", s, "``"),
        Haddock if attr.has_class("identifier") => weavon_data::concat3("'", s, "'"),
        Haddock if attr.has_class("module") => weavon_data::concat3("\"", s, "\""),
        Haddock => weavon_data::concat3("@", &(escape(f, s)), "@"),
        Vimdoc => weavon_data::concat3("`", s, "`"),
        _ => s.to_string(),
    }
}

fn math_markup(f: Format, kind: MathType, s: &str) -> String {
    use Format::*;
    match f {
        Textile => weavon_data::concat3(
            "<span class=\"math\">",
            &(weavon_html::shared::escape_text(s, false).replace('"', "&quot;")),
            "</span>",
        ),
        Haddock => {
            if kind == MathType::DisplayMath {
                weavon_data::concat3("\\[", s, "\\]")
            } else {
                weavon_data::concat3("\\(", s, "\\)")
            }
        }
        Vimdoc => weavon_data::concat3("`$", s, "$`"),
        T2t if kind == MathType::DisplayMath => weavon_data::concat3("$$", s, "$$"),
        T2t => weavon_data::concat3("$", s, "$"),
        _ => s.to_string(),
    }
}

fn raw_inline(f: Format, format: &RawFormat, s: &str) -> Doc {
    use Format::*;
    if f == Muse && format.as_str() != FormatId::Muse {
        literal(weavon_data::concat5(
            "<literal style=\"",
            format.as_str(),
            "\">",
            s,
            "</literal>",
        ))
    } else if f == T2t
        && format
            .as_str()
            .eq_ignore_ascii_case(FormatId::Html.as_str())
    {
        // txt2tags passes tagged text through between doubled quotes.
        literal(weavon_data::concat3("\"\"", s, "\"\""))
    } else if format.as_str() == FormatId::Html && f == Textile
        || Format::get(format.as_str()) == Some(f)
    {
        literal(s)
    } else {
        Doc::default()
    }
}

fn muse_emph_tag(next: Option<&Inline>) -> bool {
    matches!(next, Some(Inline::Str(text)) if text.starts_with(char::is_alphanumeric)
        || muse_verbatim(text))
}

/// One piece of a Muse emphasis run: the contents of an emphasis node, or
/// the text of math that renders as one emphasis.
enum MusePart<'d> {
    Inlines(&'d [Inline]),
    Math(String),
}

impl<'d> State<'_, 'd> {
    /// Collects the emphasis nodes from `start` on that Muse writes as one
    /// emphasis. Math that renders as one emphasis joins a run of emphasis.
    /// Returns `None` when the node at `start` does not open a run.
    fn muse_emphasis_run(
        &mut self,
        xs: &'d [Inline],
        start: usize,
    ) -> Result<Option<(Vec<MusePart<'d>>, usize)>> {
        let emph = !matches!(xs.get(start), Some(Inline::Strong(_)));
        let mut parts = Vec::new();
        let mut end = start;
        for (i, x) in xs.iter().enumerate().skip(start) {
            match x {
                Inline::Emph(items) | Inline::SmallCaps(items) if emph => {
                    parts.push(MusePart::Inlines(items.as_slice()));
                }
                Inline::Strong(items) if !emph => parts.push(MusePart::Inlines(items.as_slice())),
                Inline::Math(kind, tex) if emph => match self.muse_math_emphasis(*kind, tex)? {
                    Some(inner) => parts.push(MusePart::Math(inner)),
                    None => break,
                },
                x if is_empty_str(x) => continue,
                _ => break,
            }
            end = i + 1;
        }
        Ok((!parts.is_empty()).then_some((parts, end)))
    }

    /// Returns the text inside `*…*` when math renders as one emphasis.
    fn muse_math_emphasis(&mut self, kind: MathType, tex: &'d Text) -> Result<Option<String>> {
        let rendered = self.muse_math(kind, tex)?;
        Ok(muse_single_emphasis(&rendered).map(str::to_owned))
    }

    /// Tells whether emphasis before `next` needs a tag. Math that renders
    /// as a word counts as one.
    fn muse_next_tag(&mut self, next: Option<&'d Inline>) -> Result<bool> {
        if let Some(Inline::Math(kind, tex)) = next {
            return Ok(self
                .muse_math(*kind, tex)?
                .starts_with(char::is_alphanumeric));
        }
        Ok(muse_emph_tag(next))
    }

    /// Converts each math node once, so it reports each warning once.
    fn muse_math(&mut self, kind: MathType, tex: &'d Text) -> Result<String> {
        let key = std::ptr::from_ref(tex);
        if let Some(rendered) = self.muse_maths.get(&key) {
            return Ok(rendered.clone());
        }
        let doc = self.math(kind, tex)?;
        let rendered = self.render_unwrapped(&doc)?;
        self.muse_maths.insert(key, rendered.clone());
        Ok(rendered)
    }
}

/// Returns the text inside `*…*` when the rendered math is one emphasis.
fn muse_single_emphasis(rendered: &str) -> Option<&str> {
    let inner = rendered.strip_prefix('*')?.strip_suffix('*')?;
    (!inner.is_empty() && !inner.contains(['*', '<', '\n'])).then_some(inner)
}

/// Tells whether a word reads as a Muse rule: four or more dashes.
fn muse_rule(text: &str) -> bool {
    text.len() >= 4 && text.bytes().all(|b| b == b'-')
}

/// Tells whether a word reads as a Muse list marker: a dash, or digits,
/// lowercase letters or one uppercase letter before a period.
fn muse_list_marker(text: &str) -> bool {
    if text == "-" {
        return true;
    }
    let Some(label) = text.strip_suffix('.') else {
        return false;
    };
    !label.is_empty()
        && (label.bytes().all(|b| b.is_ascii_digit())
            || label.bytes().all(|b| b.is_ascii_lowercase())
            || label.len() == 1 && label.bytes().all(|b| b.is_ascii_uppercase()))
}

fn is_empty_str(x: &Inline) -> bool {
    matches!(x, Inline::Str(text) if text.is_empty())
}

/// Tells whether emphasis contents are empty or start or end with white
/// space, which Muse cannot mark with `*`, so Pandoc writes a tag.
fn muse_loose(parts: &[MusePart<'_>]) -> bool {
    fn loose(x: Option<Option<&Inline>>, edge: fn(&str) -> Option<char>) -> bool {
        match x {
            None | Some(Some(Inline::Space | Inline::SoftBreak)) => true,
            Some(Some(Inline::Str(text))) => edge(text).is_some_and(char::is_whitespace),
            _ => false,
        }
    }
    // Math text never starts or ends with white space, so it stands in as
    // `None`.
    let nodes = || {
        parts
            .iter()
            .flat_map(|part| match part {
                MusePart::Inlines(items) => items.iter().map(Some).collect::<Vec<_>>(),
                MusePart::Math(_) => vec![None],
            })
            .filter(|x| !x.is_some_and(is_empty_str))
    };
    loose(nodes().next(), |text| text.chars().next())
        || loose(nodes().next_back(), |text| text.chars().next_back())
}

/// Writes Muse code as `=…=`, or as a `<code>` tag when the text cannot sit
/// between `=` marks.
fn muse_code(s: &str) -> String {
    if s.is_empty()
        || s.contains('=')
        || s.starts_with(char::is_whitespace)
        || s.ends_with(char::is_whitespace)
    {
        weavon_data::concat3("<code>", s, "</code>")
    } else {
        weavon_data::concat3("=", s, "=")
    }
}

/// Tells whether a Muse word needs `<verbatim>`, because it holds markup
/// characters or a `::` that would read as a definition.
fn muse_verbatim(text: &str) -> bool {
    text.contains(['*', '=', '#', '<', '|']) || text.contains("::")
}

fn escape(format: Format, s: &str) -> Cow<'_, str> {
    if format == Format::Muse && muse_verbatim(s) {
        let text = s.replace("</verbatim>", "<</verbatim><verbatim>/verbatim>");
        return Cow::Owned(weavon_data::concat3("<verbatim>", &text, "</verbatim>"));
    }
    if format == Format::T2t {
        return t2t_escape(s);
    }
    let Some(start) = s.find(|c| escape_of(format, c).is_some()) else {
        return Cow::Borrowed(s);
    };
    let mut out = String::with_capacity(s.len());
    out.push_str(s.at(..start));
    for c in s.at(start..).chars() {
        match escape_of(format, c) {
            Some(Escaped::Text(text)) => out.push_str(text),
            Some(Escaped::NumericReference) => {
                out.push_str(&weavon_data::wrap_u64("&#", u64::from(c as u32), ";"));
            }
            Some(Escaped::BackslashBefore) => {
                out.push('\\');
                out.push(c);
            }
            None => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// Wraps each doubled txt2tags markup pair in a word in `%%` so it reads as
/// text, scanning left to right.
pub(super) fn t2t_escape(s: &str) -> Cow<'_, str> {
    const PAIRS: [&str; 5] = ["--", "**", "//", "__", "``"];
    let at = |i: usize| PAIRS.iter().any(|pair| s.at(i..).starts_with(pair));
    if !s.char_indices().any(|(i, _)| at(i)) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 8);
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        if at(i) {
            out.push_str("%%");
            out.push_str(s.at(i..i + 2));
            out.push_str("%%");
            chars.next();
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

enum Escaped {
    Text(&'static str),
    NumericReference,
    BackslashBefore,
}

fn escape_of(format: Format, c: char) -> Option<Escaped> {
    Some(Escaped::Text(match (format, c) {
        (Format::Textile, '<') => "&lt;",
        (Format::Textile, '>') => "&gt;",
        (Format::Textile, '&') => "&amp;",
        (Format::Textile, '"') => "&quot;",
        (Format::Textile, '*' | '+' | '-' | '@' | '_' | '|') => {
            return Some(Escaped::NumericReference);
        }
        (Format::Textile | Format::Vimdoc, '’') => "'",
        (Format::Vimdoc, '—') => "---",
        (Format::Vimdoc, '–') => "--",
        (Format::Vimdoc, '…') => "...",
        (Format::Textile, '—') => " -- ",
        (Format::Textile, '–') => " - ",
        (Format::Textile, '…') => "...",
        (Format::Haddock, '/' | '\'' | '`' | '"' | '@' | '<' | '\\') => {
            return Some(Escaped::BackslashBefore);
        }
        _ => return None,
    }))
}
