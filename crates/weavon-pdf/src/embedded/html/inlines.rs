//! Inlines from the parts of a sequence: text, `<a href>`, `<img>` and
//! `<br>`. A style tag stays a raw inline for the layout.

use weavon_ast::slicing::EditExt as _;
use weavon_ast::{Inline, Target, Text};
use weavon_core::NodePath;
use weavon_core::shared::{IntoText, text_from};
use weavon_tagsoup::{Token, TokenKind};

use super::parse::{Elem, Part, Tok};
use super::{Converter, Element, Place, Sequence, Source, attr_of, attribute, words};
use crate::PdfResult;

/// The keys of the HTML attributes that a link keeps.
const LINK_KEYS: [&str; 1] = ["style"];

pub(super) struct InlineOut {
    parent: NodePath,
    pub(super) inlines: Vec<Inline>,
    /// Leading and trailing spaces go, as at the edges of a paragraph.
    trim: bool,
}

impl InlineOut {
    pub(super) fn new(parent: NodePath, trim: bool) -> Self {
        InlineOut {
            parent,
            inlines: Vec::new(),
            trim,
        }
    }

    fn next(&self) -> NodePath {
        self.parent
            .child(u32::try_from(self.inlines.len()).unwrap_or(u32::MAX))
    }

    /// Returns the inlines without the trailing spaces of a trimmed list.
    pub(super) fn finish(mut self) -> Vec<Inline> {
        while self.trim && self.inlines.last().is_some_and(is_space) {
            self.inlines.pop();
        }
        self.inlines
    }
}

impl Converter<'_> {
    pub(super) fn inline_parts(
        &mut self,
        sequence: &mut Sequence,
        parts: Vec<Part>,
        out: &mut InlineOut,
        depth: usize,
    ) -> PdfResult<()> {
        for part in parts {
            match part {
                Part::Text(tok) => {
                    let Some(TokenKind::Text(text)) = sequence.token(tok).map(|t| &t.kind) else {
                        continue;
                    };
                    let start = out.inlines.len();
                    words(text, &mut out.inlines);
                    if out.trim && start == 0 && out.inlines.first().is_some_and(is_space) {
                        out.inlines.remove_at(0);
                    }
                    if out.inlines.len() > start {
                        sequence.mark(tok, true);
                    }
                }
                Part::Style(tok) => {
                    sequence.mark(tok, true);
                    self.raw_token(sequence, tok, out);
                }
                Part::Pass(tok) if sequence.is_used(tok.item) => {
                    sequence.mark(tok, false);
                    self.raw_token(sequence, tok, out);
                }
                Part::Pass(tok) => self.native_inline(sequence, tok.item, out, depth)?,
                Part::Native(item) => self.native_inline(sequence, item, out, depth)?,
                Part::Elem(elem) => self.inline_elem(sequence, *elem, out, depth)?,
            }
        }
        Ok(())
    }

    fn raw_token(&mut self, sequence: &Sequence, tok: Tok, out: &mut InlineOut) {
        if let Some(inline) = sequence.raw_inline(tok) {
            self.origins
                .generated(out.next(), sequence.original(tok.item));
            out.inlines.push(inline);
        }
    }

    fn native_inline(
        &mut self,
        sequence: &mut Sequence,
        item: u32,
        out: &mut InlineOut,
        depth: usize,
    ) -> PdfResult<()> {
        let prepared = out.next();
        let Some(Source::Inline(mut inline)) = self.take_source(sequence, item, prepared.clone())
        else {
            return Ok(());
        };
        let place = Place {
            original: sequence.original(item),
            prepared,
        };
        self.walk_inline(&mut inline, &place, depth + 1)?;
        out.inlines.push(inline);
        Ok(())
    }

    fn inline_elem(
        &mut self,
        sequence: &mut Sequence,
        elem: Elem,
        out: &mut InlineOut,
        depth: usize,
    ) -> PdfResult<()> {
        let path = out.next();
        let origin = sequence.original(elem.open.item);
        let inline = match elem.element {
            Element::A => self.anchor(sequence, elem, path.clone(), depth)?,
            Element::Img => match sequence.token(elem.open).and_then(|t| self.image(t, &path)) {
                Some((inline, url)) => {
                    sequence.mark(elem.open, true);
                    if let Some(outcome) = sequence.outcome(elem.open.item) {
                        outcome.images.push(url);
                    }
                    inline
                }
                None => {
                    sequence.mark(elem.open, false);
                    self.raw_token(sequence, elem.open, out);
                    return Ok(());
                }
            },
            Element::Br => {
                sequence.mark(elem.open, true);
                Inline::LineBreak
            }
            _ => {
                self.mark_elem(sequence, &elem, false);
                self.raw_token(sequence, elem.open, out);
                return self.inline_parts(sequence, elem.parts, out, depth);
            }
        };
        self.origins.generated(path, origin);
        out.inlines.push(inline);
        Ok(())
    }

    /// Makes a link of an `<a href>`. A destination that the PDF must not
    /// open, such as `javascript:`, keeps only the text and is lost. An
    /// `<a>` without `href` is a span with the identifier of its `id` or
    /// `name`.
    fn anchor(
        &mut self,
        sequence: &mut Sequence,
        elem: Elem,
        path: NodePath,
        depth: usize,
    ) -> PdfResult<Inline> {
        let mut attr = self.open_attr(sequence, &elem, &LINK_KEYS);
        let (href, title) = match sequence.token(elem.open) {
            Some(token) => (
                attribute(token, "href").map(|href| href.trim().to_owned()),
                attribute(token, "title").unwrap_or_default().to_owned(),
            ),
            None => (None, String::new()),
        };
        let mut children = InlineOut::new(path, false);
        self.inline_parts(sequence, elem.parts, &mut children, depth + 1)?;
        let children = children.finish();
        Ok(match href {
            Some(url) if crate::embedded::layout::accepts_link(&url) => {
                Inline::link(attr, children, Target::new(url, title))
            }
            Some(url) => {
                if let Some(outcome) = sequence.outcome(elem.open.item) {
                    outcome.destinations.push(url);
                }
                Inline::span(attr, children)
            }
            None => {
                if attr.id.is_empty()
                    && let Some(name) = sequence.token(elem.open).and_then(|t| attribute(t, "name"))
                {
                    attr.id = name.trim().into_text();
                }
                Inline::span(attr, children)
            }
        })
    }

    /// Makes an image of an `<img>` with a `src`. Returns the image and its
    /// source. An empty `alt` marks decoration. A `title` that starts with
    /// `fig:` gets a leading space, so that the image does not become a
    /// captioned figure.
    fn image(&mut self, token: &Token, path: &NodePath) -> Option<(Inline, String)> {
        let src = attribute(token, "src")?.trim();
        if src.is_empty() {
            return None;
        }
        let mut attr = attr_of(token, &["style"]);
        for key in ["width", "height"] {
            let value = style_length(token, key).or_else(|| attribute(token, key));
            if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
                attr.attributes.push((key.into_text(), value.into_text()));
            }
        }
        let alt = attribute(token, "alt");
        if alt.is_some_and(|alt| alt.trim_ascii().is_empty()) {
            self.decorative.push(path.clone());
        }
        let mut description = Vec::new();
        words(alt.unwrap_or_default().trim_ascii(), &mut description);
        let title = attribute(token, "title").unwrap_or_default();
        let title: Text = if title.starts_with("fig:") {
            text_from(" ") + title
        } else {
            title.into_text()
        };
        let target = Target {
            url: src.into_text(),
            title,
        };
        Some((Inline::image(attr, description, target), src.to_owned()))
    }
}

fn is_space(inline: &Inline) -> bool {
    matches!(inline, Inline::Space | Inline::SoftBreak)
}

/// Returns the value of a `width` or `height` declaration of the `style`
/// attribute, which has precedence over the attribute of the same name.
fn style_length<'t>(token: &'t Token, key: &str) -> Option<&'t str> {
    attribute(token, "style")?
        .split(';')
        .filter_map(|declaration| declaration.split_once(':'))
        .filter(|(name, _)| name.trim().eq_ignore_ascii_case(key))
        .map(|(_, value)| value.trim())
        .next_back()
}
