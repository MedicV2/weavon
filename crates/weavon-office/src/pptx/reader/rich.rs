//! Native-mode text of a slide: run formatting, links, lists and math.
//!
//! Compat mode keeps the flat text of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> (see `paragraph_text` in
//! the parent module). Native mode reads each run of a paragraph with its
//! formatting, so that a PPTX file round-trips the inline content that the
//! writer emits.

use weavon_archive::omml::{M_NS_TRANSITIONAL as MATH, omml_element_to_tex};
use weavon_archive::xml::XmlElement;
use weavon_ast::{
    Attr, Block, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, MathType, Target, Text,
};

use crate::package::{A, RelIndex, internal_target, rel_attr};

const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
/// The `mc:Choice` requirements that this reader understands. A choice with
/// other requirements gives the `mc:Fallback` content.
const KNOWN_REQUIREMENTS: [&str; 2] = ["a14", "m"];

/// Reads the formatted text of the shapes of one slide part.
pub(super) struct RichText<'a> {
    /// The slide part, for internal relationship targets.
    pub path: &'a str,
    pub rels: &'a RelIndex,
    /// The slide number for each slide part, for slide-jump links.
    pub slides: &'a [(String, usize)],
    pub max_depth: usize,
    pub native: bool,
}

/// The formatting of one run.
#[derive(Clone, Debug, Default, PartialEq)]
struct Style<'a> {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
    baseline: i8,
    language: Option<&'a str>,
}

enum Piece<'a> {
    Text(Style<'a>, String),
    Break,
    Math(MathType, Text),
}

/// The list kind of a paragraph.
#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Para,
    Bullet,
    Ordered(ListAttributes),
}

impl Kind {
    /// Returns `true` when an item of kind `next` continues a list of this
    /// kind. Only the first item of a list has the start number.
    fn continues(&self, next: &Kind) -> bool {
        match (self, next) {
            (Kind::Ordered(list), Kind::Ordered(item)) => {
                list.style == item.style && list.delim == item.delim
            }
            _ => self == next,
        }
    }
}

struct OpenList {
    level: u8,
    kind: Kind,
    items: Vec<Vec<Block>>,
}

impl RichText<'_> {
    /// Appends the paragraphs of the text body `body` to `output`.
    ///
    /// A paragraph with an explicit bullet (`a:buChar`, `a:buAutoNum`) is a
    /// list item. When `list_default` is set (a body placeholder), a
    /// paragraph without `a:buNone` is a bullet item too: it inherits the
    /// bullet of the layout, as in the files of Pandoc and PowerPoint.
    pub(super) fn body(&self, body: &XmlElement, list_default: bool, output: &mut Vec<Block>) {
        let mut open: Vec<OpenList> = Vec::new();
        for para in body.children_ns(A, "p") {
            let inlines = self.paragraph(para);
            let (kind, level) = paragraph_kind(para, list_default);
            if kind == Kind::Para {
                close_lists(&mut open, 0, output);
                if !inlines.is_empty() || !self.native {
                    output.push(Block::Para(inlines));
                }
                continue;
            }
            if inlines.is_empty() {
                continue;
            }
            close_lists(&mut open, level.saturating_add(1), output);
            if open
                .last()
                .is_some_and(|list| list.level == level && !list.kind.continues(&kind))
            {
                close_lists(&mut open, level, output);
            }
            let item = vec![Block::Plain(inlines)];
            match open.last_mut() {
                Some(list) if list.level == level => list.items.push(item),
                _ => open.push(OpenList {
                    level,
                    kind,
                    items: vec![item],
                }),
            }
        }
        close_lists(&mut open, 0, output);
    }

    /// Returns the blocks of a table cell: one `Plain` for one paragraph,
    /// else one `Para` for each paragraph with content.
    pub(super) fn cell(&self, body: &XmlElement) -> Vec<Block> {
        let mut paragraphs: Vec<_> = body
            .children_ns(A, "p")
            .map(|para| without_end_space(self.paragraph(para)))
            .filter(|inlines| !self.native || !inlines.is_empty())
            .collect();
        match paragraphs.len() {
            0 => Vec::new(),
            1 => vec![Block::Plain(paragraphs.remove(0))],
            _ => paragraphs.into_iter().map(Block::Para).collect(),
        }
    }

    /// Returns the inlines of all the paragraphs of `body`, separated by
    /// spaces (for a slide title).
    pub(super) fn line(&self, body: &XmlElement) -> Vec<Inline> {
        let mut inlines = Vec::new();
        for para in body.children_ns(A, "p") {
            let content = self.paragraph(para);
            if content.is_empty() {
                continue;
            }
            if !inlines.is_empty() {
                inlines.push(Inline::Space);
            }
            inlines.extend(content);
        }
        if self.native {
            return inlines;
        }
        let spaced = inlines.into_iter().map(|inline| match inline {
            Inline::LineBreak => Inline::Space,
            other => other,
        });
        without_end_space(normalize_spaces(spaced.collect(), false))
    }

    /// Returns the inlines of the paragraph `para`.
    fn paragraph(&self, para: &XmlElement) -> Vec<Inline> {
        let mut pieces: Vec<(Option<(Text, Text)>, Piece)> = Vec::new();
        let mut stack = vec![para.elements()];
        while let Some(children) = stack.last_mut() {
            let Some(child) = children.next() else {
                stack.pop();
                continue;
            };
            match (child.name.ns.as_deref(), child.name.local.as_str()) {
                (Some(A), "r" | "fld") => {
                    let props = child.child(A, "rPr");
                    let text = child.child(A, "t").map(XmlElement::text);
                    if let Some(text) = text.filter(|text| !text.is_empty()) {
                        pieces.push((
                            props.and_then(|props| self.link(props)),
                            Piece::Text(
                                props.map(|p| style(p, self.native)).unwrap_or_default(),
                                text.into(),
                            ),
                        ));
                    }
                }
                (Some(A), "br") => pieces.push((None, Piece::Break)),
                (Some(MC), "AlternateContent") => {
                    if let Some(chosen) = alternate_content(child) {
                        stack.push(chosen.elements());
                    }
                }
                (Some(MATH), _) => self.math(child, &mut pieces),
                // `a14:m` and other wrappers of OMML.
                (_, "m") => {
                    for math in child.elements() {
                        self.math(math, &mut pieces);
                    }
                }
                _ => {}
            }
        }
        build_inlines(pieces, self.native)
    }

    fn math(&self, element: &XmlElement, pieces: &mut Vec<(Option<(Text, Text)>, Piece<'_>)>) {
        if element.name.ns.as_deref() != Some(MATH) {
            return;
        }
        match element.name.local.as_str() {
            "oMathPara" => {
                for math in element.children_ns(MATH, "oMath") {
                    if let Some(tex) = omml_element_to_tex(math, self.max_depth) {
                        pieces.push((None, Piece::Math(MathType::DisplayMath, tex)));
                    }
                }
            }
            "oMath" => {
                if let Some(tex) = omml_element_to_tex(element, self.max_depth) {
                    pieces.push((None, Piece::Math(MathType::InlineMath, tex)));
                }
            }
            _ => {}
        }
    }

    /// Returns the relationship id and target of the `a:hlinkClick` of a run.
    fn link(&self, props: &XmlElement) -> Option<(Text, Text)> {
        let click = props.child(A, "hlinkClick")?;
        let id = rel_attr(click, "id")?;
        let rel = self.rels.get(id)?;
        if rel.external || rel.target.starts_with('#') {
            return Some((weavon_core::shared::text_from(id), rel.target.clone()));
        }
        if !self.native {
            return None;
        }
        let action = click.attr_unqualified("action").unwrap_or_default();
        if !action.contains("hlinksldjump") {
            return None;
        }
        let target = internal_target(self.path, rel)?;
        let number = self
            .slides
            .iter()
            .find(|(k, _)| k == &target)
            .map(|(_, n)| n)?;
        Some((
            weavon_core::shared::text_from(id),
            weavon_core::shared::text_owned(weavon_data::prefix_u64("#slide-", (*number) as u64)),
        ))
    }
}

/// Returns the list kind and level of a paragraph.
fn paragraph_kind(para: &XmlElement, list_default: bool) -> (Kind, u8) {
    let props = para.child(A, "pPr");
    let level = props
        .and_then(|props| props.attr_unqualified("lvl"))
        .and_then(|level| level.parse::<u8>().ok())
        .unwrap_or(0)
        .min(8);
    let has = |name| props.is_some_and(|props| props.child(A, name).is_some());
    let kind = if has("buNone") {
        Kind::Para
    } else if let Some(number) = props.and_then(|props| props.child(A, "buAutoNum")) {
        Kind::Ordered(number_attributes(number))
    } else if has("buChar") || has("buBlip") || list_default {
        Kind::Bullet
    } else {
        Kind::Para
    };
    (kind, level)
}

/// Returns the list attributes of an `a:buAutoNum` element.
fn number_attributes(number: &XmlElement) -> ListAttributes {
    let kind = number.attr_unqualified("type").unwrap_or("arabicPeriod");
    let style = if kind.starts_with("romanLc") {
        ListNumberStyle::LowerRoman
    } else if kind.starts_with("romanUc") {
        ListNumberStyle::UpperRoman
    } else if kind.starts_with("alphaLc") {
        ListNumberStyle::LowerAlpha
    } else if kind.starts_with("alphaUc") {
        ListNumberStyle::UpperAlpha
    } else {
        ListNumberStyle::Decimal
    };
    let delim = if kind.ends_with("ParenBoth") {
        ListNumberDelim::TwoParens
    } else if kind.ends_with("ParenR") {
        ListNumberDelim::OneParen
    } else {
        ListNumberDelim::Period
    };
    let start = number
        .attr_unqualified("startAt")
        .and_then(weavon_data::parse_i64)
        .unwrap_or(1);
    ListAttributes {
        start,
        style,
        delim,
    }
}

/// Closes each open list at `level` or deeper. A closed list goes into the
/// last item of its parent list, else into `output`.
fn close_lists(open: &mut Vec<OpenList>, level: u8, output: &mut Vec<Block>) {
    while open.last().is_some_and(|list| list.level >= level) {
        let Some(list) = open.pop() else { break };
        let block = match list.kind {
            Kind::Ordered(attributes) => Block::ordered_list(attributes, list.items),
            _ => Block::BulletList(list.items),
        };
        match open.last_mut().map(|parent| &mut parent.items) {
            Some(items) => match items.last_mut() {
                Some(item) => item.push(block),
                None => items.push(vec![block]),
            },
            None => output.push(block),
        }
    }
}

/// Returns the chosen branch of `mc:AlternateContent`: a choice that needs
/// only known namespaces, else the fallback, else the first choice.
fn alternate_content(element: &XmlElement) -> Option<&XmlElement> {
    let mut choices = element.children_ns(MC, "Choice");
    element
        .children_ns(MC, "Choice")
        .find(|choice| {
            choice
                .attr_unqualified("Requires")
                .unwrap_or_default()
                .split_whitespace()
                .all(|prefix| KNOWN_REQUIREMENTS.contains(&prefix))
        })
        .or_else(|| element.child(MC, "Fallback"))
        .or_else(|| choices.next())
}

/// Returns the chosen branch of a shape-level `mc:AlternateContent`.
pub(super) fn chosen_shapes(element: &XmlElement) -> Option<&XmlElement> {
    (element.name.ns.as_deref() == Some(MC) && element.name.local == "AlternateContent")
        .then(|| alternate_content(element))
        .flatten()
}

fn style(props: &XmlElement, native: bool) -> Style<'_> {
    let on = |name| matches!(props.attr_unqualified(name), Some("1" | "true"));
    let typeface = props
        .child(A, "latin")
        .and_then(|latin| latin.attr_unqualified("typeface"))
        .unwrap_or_default();
    let baseline = props
        .attr_unqualified("baseline")
        .and_then(weavon_data::parse_i64)
        .unwrap_or(0);
    Style {
        bold: on("b"),
        italic: on("i"),
        underline: native
            && props
                .attr_unqualified("u")
                .is_some_and(|value| value != "none"),
        strike: props
            .attr_unqualified("strike")
            .is_some_and(|value| value != "noStrike"),
        code: is_monospace(typeface),
        baseline: baseline.signum() as i8,
        language: props
            .attr_unqualified("lang")
            .filter(|lang| native && !lang.is_empty()),
    }
}

fn is_monospace(typeface: &str) -> bool {
    let name = typeface.to_ascii_lowercase();
    ["courier", "consolas", "menlo", "monaco", "lucida console"]
        .iter()
        .any(|known| name.starts_with(known))
        || name.contains("mono")
}

/// Groups the pieces of a paragraph into inlines: runs with one link become
/// one `Link`, and adjacent runs with one style become one formatted span.
fn build_inlines(mut pieces: Vec<(Option<(Text, Text)>, Piece<'_>)>, native: bool) -> Vec<Inline> {
    if native {
        // Keep explicit changes, but do not wrap every default language run.
        let mut languages = pieces.iter().filter_map(|(_, piece)| match piece {
            Piece::Text(style, text) if !text.trim_matches(is_space).is_empty() => style.language,
            _ => None,
        });
        let mixed = languages
            .next()
            .is_some_and(|first| languages.any(|lang| !first.eq_ignore_ascii_case(lang)));
        if !mixed {
            for (_, piece) in &mut pieces {
                if let Piece::Text(style, _) = piece {
                    style.language = None;
                }
            }
        }
    }
    let mut output = Vec::new();
    let mut pieces = pieces.into_iter().peekable();
    while let Some((link, piece)) = pieces.next() {
        let mut group = vec![piece];
        while let Some((_, next)) = pieces.next_if(|(next, _)| {
            if native {
                next.as_ref().map(|(_, u)| u) == link.as_ref().map(|(_, u)| u)
            } else {
                *next == link
            }
        }) {
            group.push(next);
        }
        let content = styled_inlines(group);
        match link {
            Some((_, url)) => {
                let (before, inner, after) = split_spaces(content);
                output.extend(before);
                output.push(Inline::link(
                    Attr::default(),
                    inner,
                    Target::new(url, Text::default()),
                ));
                output.extend(after);
            }
            None => output.extend(content),
        }
    }
    normalize_spaces(output, native)
}

fn styled_inlines(pieces: Vec<Piece<'_>>) -> Vec<Inline> {
    let mut output = Vec::new();
    let mut pieces = pieces.into_iter().peekable();
    while let Some(piece) = pieces.next() {
        match piece {
            Piece::Break => output.push(Inline::LineBreak),
            Piece::Math(kind, tex) => output.push(Inline::Math(kind, tex)),
            Piece::Text(style, mut text) => {
                while let Some(Piece::Text(_, next)) =
                    pieces.next_if(|next| matches!(next, Piece::Text(next, _) if *next == style))
                {
                    text.push_str(&next);
                }
                output.extend(format_text(&style, &text));
            }
        }
    }
    output
}

/// Returns the inlines of the text of one run with its formatting. The
/// spaces at the two ends stay outside the formatting.
fn format_text(style: &Style<'_>, text: &str) -> Vec<Inline> {
    if *style == Style::default() {
        return words(text);
    }
    let trimmed = text.trim_matches(is_space);
    let mut output = Vec::new();
    if trimmed.len() < text.len() && text.starts_with(is_space) {
        output.push(Inline::Space);
    }
    if !trimmed.is_empty() {
        let mut inner = if style.code {
            vec![Inline::code(
                Attr::default(),
                weavon_core::shared::text_from(trimmed),
            )]
        } else {
            words(trimmed)
        };
        if style.bold {
            inner = vec![Inline::Strong(inner)];
        }
        if style.italic {
            inner = vec![Inline::Emph(inner)];
        }
        if style.strike {
            inner = vec![Inline::Strikeout(inner)];
        }
        if style.underline {
            inner = vec![Inline::Underline(inner)];
        }
        match style.baseline {
            1 => inner = vec![Inline::Superscript(inner)],
            -1 => inner = vec![Inline::Subscript(inner)],
            _ => {}
        }
        if let Some(language) = style.language {
            let attr = Attr::new("", vec![], vec![("lang".into(), language.into())]);
            inner = vec![Inline::span(attr, inner)];
        }
        output.extend(inner);
    }
    if !trimmed.is_empty() && text.ends_with(is_space) {
        output.push(Inline::Space);
    }
    output
}

fn is_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r')
}

/// Splits text into `Str` and `Space` inlines.
fn words(text: &str) -> Vec<Inline> {
    let mut output = Vec::new();
    for (index, word) in text.split(is_space).enumerate() {
        if index > 0 {
            output.push(Inline::Space);
        }
        if !word.is_empty() {
            output.push(Inline::Str(weavon_core::shared::text_from(word)));
        }
    }
    output
}

/// Moves the spaces at the two ends of `inlines` out of a link.
fn split_spaces(mut inlines: Vec<Inline>) -> (Vec<Inline>, Vec<Inline>, Vec<Inline>) {
    let mut before = Vec::new();
    let mut after = Vec::new();
    if inlines.len() > 1 && inlines.first() == Some(&Inline::Space) {
        before.push(inlines.remove(0));
    }
    if inlines.len() > 1 && inlines.last() == Some(&Inline::Space) {
        after.extend(inlines.pop());
    }
    (before, inlines, after)
}

fn without_end_space(mut inlines: Vec<Inline>) -> Vec<Inline> {
    if inlines.last() == Some(&Inline::Space) {
        inlines.pop();
    }
    inlines
}

/// Removes repeated spaces. Native mode also removes the spaces at the two
/// ends of a paragraph. Compat mode keeps one space at each end.
fn normalize_spaces(inlines: Vec<Inline>, native: bool) -> Vec<Inline> {
    let mut output: Vec<Inline> = Vec::with_capacity(inlines.len());
    for inline in inlines {
        let space = inline == Inline::Space;
        let after_space = if native {
            matches!(
                output.last(),
                None | Some(Inline::Space | Inline::LineBreak)
            )
        } else {
            matches!(output.last(), Some(Inline::Space | Inline::LineBreak))
        };
        if space && after_space {
            continue;
        }
        if inline == Inline::LineBreak && output.last() == Some(&Inline::Space) {
            output.pop();
        }
        output.push(inline);
    }
    if native && output.last() == Some(&Inline::Space) {
        output.pop();
    }
    output
}
