use std::borrow::Cow;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText as _;

use weavon_ast::ucd::{GeneralCategory, general_category_15_1};
use weavon_ast::{Attr, Block, Inline, MathType, QuoteType, Target};
use weavon_core::FormatId;
use weavon_core::WrapOption;
use weavon_layout::{
    Doc, Trailing, chomp, chomp_trailing, cr, empty, hcat, literal, space, strip_prefix,
    strip_suffix, text,
};

use super::marks::{self, Around, Body, Edge, Edges, Form, Kind};
use super::{Dialect, Renderer};

/// How the writer selects the mark of a format.
#[derive(Clone, Copy)]
enum Marks {
    /// Pandoc's pairing: the unconstrained mark when the item is joined.
    Pandoc(bool),
    /// The rule of [`marks::form`], with the edges next to the item.
    Native(Around),
}

impl Renderer<'_> {
    pub(super) fn inlines(&self, inlines: &[Inline], in_link: bool, in_table: bool) -> Doc {
        self.inlines_in(inlines, in_link, in_table, Around::default())
    }

    fn inlines_in(&self, inlines: &[Inline], in_link: bool, in_table: bool, outer: Around) -> Doc {
        if self.options.native_features {
            let edges = Edges { in_link, in_table }.around(inlines, outer);
            hcat(inlines.iter().zip(edges).map(|(inline, around)| {
                self.inline(inline, in_link, in_table, Marks::Native(around))
            }))
        } else {
            hcat(paired_inlines(inlines).map(|(inline, adjacent)| {
                self.inline(inline, in_link, in_table, Marks::Pandoc(adjacent))
            }))
        }
    }

    /// Selects the form of a format with the body edges `body`.
    fn form(&self, marks: Marks, kind: Kind, body: Body) -> Form {
        match marks {
            Marks::Pandoc(false) => Form::Constrained,
            Marks::Pandoc(true) => Form::Unconstrained,
            Marks::Native(around) => marks::form(kind, around, body),
        }
    }

    /// Places display math on separate lines within a paragraph.
    pub(super) fn paragraph(&self, mut inlines: &[Inline], in_table: bool) -> Doc {
        let mut out = empty();
        while let Some(index) = inlines
            .iter()
            .position(|node| matches!(node, Inline::Math(MathType::DisplayMath, _)))
        {
            out = out.above(chomp(self.lead(&inlines[..index], in_table)));
            out = out.above_blank(self.inlines(&inlines[index..=index], false, in_table));
            inlines = inlines.get(index + 1..).unwrap_or_default();
            while matches!(inlines.first(), Some(Inline::Space | Inline::SoftBreak)) {
                inlines = inlines.get(1..).unwrap_or_default();
            }
        }
        out.above(self.lead(inlines, in_table))
    }

    /// Asciidoctor reads a paragraph whose first line starts with a space as
    /// a literal block, so native mode writes a hard break at the start of a
    /// paragraph as `{empty} +`. Pandoc writes ` +`.
    fn lead(&self, inlines: &[Inline], in_table: bool) -> Doc {
        let doc = self.inlines(inlines, false, in_table);
        if !self.options.native_features {
            return doc;
        }
        match strip_prefix(doc, " +") {
            (doc, true) => literal("{empty} +") + doc,
            (doc, false) => doc,
        }
    }

    fn inline(&self, inline: &Inline, in_link: bool, in_table: bool, marks: Marks) -> Doc {
        let native = self.options.native_features;
        let edges = Edges { in_link, in_table };
        let wrap = |open: &str, body: &[Inline], close: &str| {
            hcat([
                literal(open),
                self.inlines(body, in_link, in_table),
                literal(close),
            ])
        };
        // Writes a format with mark `mark` (`*`) and an optional `role`
        // (`[line-through]`). With `chomp`, trailing spaces move out.
        let marked = |kind: Kind, role: &str, body: &[Inline], chomp: bool| {
            let form = self.form(marks, kind, edges.of(body, chomp));
            let inside = inside(marks, kind.order, kind.mark, form);
            let body = self.inlines_in(body, in_link, in_table, inside);
            mark_up(form, role, kind.mark, body, chomp.then_some(native))
        };
        // Pandoc writes these formats with the constrained mark only.
        let roled = |role: &str, body: &[Inline]| {
            let kind = Kind {
                order: marks::MARK,
                mark: '#',
                role: true,
            };
            let marks = if native { marks } else { Marks::Pandoc(false) };
            let form = self.form(marks, kind, edges.of(body, true));
            let inside = inside(marks, kind.order, '#', form);
            let body = self.inlines_in(body, in_link, in_table, inside);
            mark_up(form, role, '#', body, Some(native))
        };
        match inline {
            Inline::Str(value) => {
                let escaped = escape(value, in_link, in_table);
                let words = escaped.split(' ').enumerate().flat_map(|(index, word)| {
                    // Asciidoctor reads a line with `::`, `:::`, `::::` or `;;`
                    // and a blank after it as a description list item.
                    let word = if native && (word.ends_with("::") || word.ends_with(";;")) {
                        text(weavon_data::concat2(word, "{empty}"))
                    } else {
                        text(word)
                    };
                    (index > 0).then(space).into_iter().chain([word])
                });
                hcat(words)
            }
            Inline::Space => space(),
            Inline::SoftBreak if self.options.wrap_text == WrapOption::WrapPreserve => cr(),
            Inline::SoftBreak => space(),
            Inline::LineBreak => hcat([literal(" +"), cr()]),
            Inline::Strong(body) => marked(STRONG, "", &self.flatten(body, Nested::Strong), true),
            Inline::Emph(body) => self.emph(body, marks, in_link, in_table),
            Inline::Strikeout(body) => roled("[line-through]", body),
            Inline::Underline(body) => roled("[.underline]", body),
            Inline::Superscript(body) | Inline::Subscript(body) => {
                let mark = if matches!(inline, Inline::Superscript(_)) {
                    "^"
                } else {
                    "~"
                };
                let inside = inside(marks, marks::SCRIPT, '^', Form::Constrained);
                let body = self.inlines_in(body, in_link, in_table, inside);
                // Asciidoctor does not see `^a b^` as a superscript, but it
                // does see `^a<U+00A0>b^`. Pandoc keeps the plain spaces, so
                // the substitution is native-only.
                if let Marks::Native(around) = marks {
                    let (body, hard_break) = match split_hard_breaks(body) {
                        Ok((body, hard_break)) if body.is_empty() => return hard_break,
                        Ok(split) => split,
                        Err(body) => (body, empty()),
                    };
                    let body = non_breaking(&body.render(None));
                    let empty = if marks::after_bracket(around) {
                        "{empty}"
                    } else {
                        ""
                    };
                    hcat([
                        literal(weavon_data::concat4(empty, mark, &body, mark)),
                        hard_break,
                    ])
                } else {
                    delimit(mark, body, mark, false)
                }
            }
            Inline::SmallCaps(body) => roled("[smallcaps]", body),
            Inline::Cite(b) => {
                let (_, body) = &**b;
                self.through(body, in_link, in_table, marks)
            }
            Inline::Quoted(kind, body) => {
                let (open, close) = match (self.dialect == Dialect::Legacy, kind) {
                    (true, QuoteType::DoubleQuote) => ("``", "''"),
                    (true, QuoteType::SingleQuote) => ("`", "'"),
                    (false, QuoteType::DoubleQuote) => ("\"`", "`\""),
                    (false, QuoteType::SingleQuote) => ("'`", "`'"),
                };
                let inside = inside(marks, marks::QUOTE, '"', Form::Constrained);
                let body = self.inlines_in(body, in_link, in_table, inside);
                if native {
                    quote_before_breaks(open, body, close)
                } else {
                    hcat([literal(open), body, literal(close)])
                }
            }
            Inline::Code(b) => {
                let (_, code) = &**b;
                let value = if self.dialect == Dialect::Legacy {
                    code.replace('`', "\\'")
                } else {
                    escape(code, false, in_table)
                };
                let kind = Kind {
                    order: marks::CODE,
                    mark: '`',
                    role: false,
                };
                let text = |ch: Option<char>| ch.map(Edge::Text);
                let body = Body {
                    first: text(value.chars().next()),
                    last: text(value.chars().next_back()),
                    moved: false,
                };
                let marks = if native { marks } else { Marks::Pandoc(false) };
                let form = self.form(marks, kind, body);
                let mark = match form {
                    Form::Constrained | Form::Fenced { .. } => "`",
                    Form::Unconstrained | Form::Separated => "``",
                };
                let (open, close) = form.guards();
                literal(weavon_data::concat5(open, mark, &value, mark, close))
            }
            Inline::Math(MathType::InlineMath, value) if self.dialect == Dialect::Legacy => {
                literal(weavon_data::concat3("latexmath:[$", value, "$]"))
            }
            Inline::Math(MathType::InlineMath, value) => {
                literal(weavon_data::concat3("latexmath:[", value, "]"))
            }
            Inline::Math(MathType::DisplayMath, value) => {
                let value = if self.dialect == Dialect::Legacy {
                    weavon_data::concat3("\\[", value, "\\]")
                } else {
                    value.to_string()
                };
                literal(weavon_data::concat3(
                    "[latexmath]\n++++\n",
                    &value,
                    "\n++++",
                ))
            }
            Inline::RawInline(b) if b.0.0.eq_ignore_ascii_case(FormatId::Asciidoc.as_str()) => {
                let (_, value) = &**b;
                literal(value)
            }
            Inline::RawInline(..) => empty(),
            Inline::Link(b) => {
                let (_, body, target) = &**b;
                self.link(body, target, in_table)
            }
            Inline::Image(b) => {
                let (attr, body, target) = &**b;
                self.image(attr, body, target, false, in_link, in_table)
            }
            Inline::Note(blocks) => match blocks.as_slice() {
                [Block::Para(body) | Block::Plain(body)] => wrap("footnote:[", body, "]"),
                _ => literal("[multiblock footnote omitted]"),
            },
            Inline::Span(b) => {
                let (attr, body) = &**b;
                if attr.id.is_empty() && attr.classes.is_empty() {
                    return self.through(body, in_link, in_table, marks);
                }
                if body.is_empty() && !attr.id.is_empty() && self.options.native_features {
                    return literal(weavon_data::concat3("[[", &(attr.id), "]]"));
                }
                let mut styles = Vec::new();
                if !attr.id.is_empty() {
                    styles.push(weavon_data::concat2("#", &(attr.id)));
                }
                styles.extend(
                    attr.classes
                        .iter()
                        .map(|class| weavon_data::concat2(".", class)),
                );
                let role = if attr.id.is_empty() && attr.classes == ["mark"] {
                    String::new()
                } else {
                    weavon_data::concat3("[", &(styles.join(" ")), "]")
                };
                let kind = Kind {
                    order: marks::MARK,
                    mark: '#',
                    role: !role.is_empty(),
                };
                marked(kind, &role, body, false)
            }
        }
    }

    /// Writes emphasis around strong as strong around emphasis, because
    /// Asciidoctor cannot open a constrained `*` right after `_`. The new
    /// emphasis is written the same way, so the swap repeats at every level.
    fn emph(&self, body: &[Inline], marks: Marks, in_link: bool, in_table: bool) -> Doc {
        let native = Some(self.options.native_features);
        match &*self.flatten(body, Nested::Emph) {
            [Inline::Strong(inner)] => {
                let inner = self.flatten(inner, Nested::Strong);
                let edge = |at_end| match &*inner {
                    [Inline::Strong(_)] => Edge::format(marks::STRONG, '*', at_end),
                    _ => Edge::format(marks::EMPH, '_', at_end),
                };
                let body = Body {
                    first: Some(edge(false)),
                    last: Some(edge(true)),
                    moved: Edges { in_link, in_table }.of(&inner, true).moved,
                };
                let form = self.form(marks, STRONG, body);
                let inside = match marks {
                    Marks::Pandoc(_) => Marks::Pandoc(false),
                    Marks::Native(around) => Marks::Native(around.inside(marks::STRONG, '*', form)),
                };
                let inner = self.emph(&inner, inside, in_link, in_table);
                mark_up(form, "", '*', inner, native)
            }
            body => {
                let edges = Edges { in_link, in_table }.of(body, true);
                let form = self.form(marks, EMPH, edges);
                let inside = inside(marks, marks::EMPH, '_', form);
                let body = self.inlines_in(body, in_link, in_table, inside);
                mark_up(form, "", '_', body, native)
            }
        }
    }

    /// Writes the body of a format that adds no mark, with its edges.
    fn through(&self, body: &[Inline], in_link: bool, in_table: bool, marks: Marks) -> Doc {
        match marks {
            Marks::Native(around) => self.inlines_in(body, in_link, in_table, around),
            Marks::Pandoc(_) => self.inlines(body, in_link, in_table),
        }
    }

    /// Strong inside strong looks the same as one level in AsciiDoc, and
    /// the repeated marks misparse, so native mode drops the inner level.
    /// The same goes for emphasis. Pandoc writes the marks, `***y***`.
    fn flatten<'a>(&self, body: &'a [Inline], kind: Nested) -> Cow<'a, [Inline]> {
        if !self.options.native_features || !body.iter().any(|inline| kind.within(inline)) {
            return Cow::Borrowed(body);
        }
        let mut out = Vec::with_capacity(body.len());
        for inline in body {
            match inline {
                Inline::Strong(inner) | Inline::Emph(inner) if kind.is(inline) => {
                    out.extend_from_slice(&self.flatten(inner, kind));
                }
                Inline::Strong(inner) => {
                    out.push(Inline::Strong(self.flatten(inner, kind).into_owned()));
                }
                Inline::Emph(inner) => {
                    out.push(Inline::Emph(self.flatten(inner, kind).into_owned()))
                }
                other => out.push(other.clone()),
            }
        }
        Cow::Owned(out)
    }

    fn link(&self, body: &[Inline], target: &Target, in_table: bool) -> Doc {
        let url = &target.url;
        let autolink = body.len() == 1
            && matches!(&body[0], Inline::Str(label)
            if label == url.strip_prefix("mailto:").unwrap_or(url));
        let explicit =
            url.contains("--") || url.contains("__") || url.contains('[') || url.contains(']');
        if autolink && !explicit {
            return literal(url.strip_prefix("mailto:").unwrap_or(url));
        }
        let prefix = if explicit {
            weavon_data::concat3("link:++", url, "++[")
        } else if ["http://", "https://", "ftp://", "mailto:"]
            .iter()
            .any(|prefix| url.starts_with(prefix))
        {
            weavon_data::concat2(url, "[")
        } else {
            weavon_data::concat3("link:", url, "[")
        };
        hcat([
            literal(prefix),
            if autolink {
                empty()
            } else {
                self.inlines(body, true, in_table)
            },
            literal("]"),
        ])
    }

    pub(super) fn image(
        &self,
        attr: &Attr,
        body: &[Inline],
        target: &Target,
        figure: bool,
        in_link: bool,
        in_table: bool,
    ) -> Doc {
        let prefix = if figure { "image::" } else { "image:" };
        let mut options = Vec::new();
        if !target.title.is_empty() {
            options.push(weavon_data::concat3(
                "title=\"",
                &(target.title.replace('"', "&quot;")),
                "\"",
            ));
        }
        for key in ["width", "height"] {
            if let Some(value) = attr
                .get(key)
                .and_then(|value| dimension(key, value, self.options.dpi))
            {
                options.push(value);
            }
        }
        let alt = if body.is_empty() || matches!(body, [Inline::Str(value)] if value.is_empty()) {
            self.inlines(&[url_alt(&target.url)], in_link, in_table)
        } else {
            self.inlines(body, in_link, in_table)
        };
        let options = if options.is_empty() {
            String::new()
        } else {
            weavon_data::concat2(",", &(options.join(",")))
        };
        literal(weavon_data::concat3(prefix, &(target.url), "["))
            + alt
            + literal(weavon_data::concat2(&options, "]"))
    }
}

/// Pandoc writes the source of an image with no alt text, without the
/// extension of its last path segment, as the alt text.
fn url_alt(url: &str) -> Inline {
    let name = url.rfind('/').map_or(0, |slash| slash + 1);
    let end = url
        .rfind('.')
        .filter(|&dot| dot >= name)
        .unwrap_or(url.len());
    Inline::Str(url.at(..end).into_text())
}

fn dimension(key: &str, value: &str, dpi: i64) -> Option<String> {
    if !value.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let boundary = value
        .find(|ch: char| !ch.is_ascii_digit() && ch != '.')
        .unwrap_or(value.len());
    let (number, unit) = value.split_at(boundary);
    let number = number
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())?;
    let pixels = weavon_ast::match_name! { unit.trim_start_matches(' '),
        "%" => return Some(format!("scaled{key}={number:.1}%")),
        "" | "px" => number,
        "in" | "inch" => number * dpi as f64,
        "cm" => number * 0.393_700_787 * dpi as f64,
        "mm" => number * 0.039_370_078_7 * dpi as f64,
        "pt" => number * (dpi as f64 / 72.0),
        "pc" => number * (dpi as f64 / 6.0),
        "em" => number * (16.5 / 96.0) * dpi as f64,
        _ => return None,
    };
    Some(weavon_data::concat3(
        key,
        "=",
        &weavon_data::i64_str(pixels as i64),
    ))
}

/// The formatting that [`Renderer::flatten`] removes from inside itself.
#[derive(Clone, Copy)]
enum Nested {
    Strong,
    Emph,
}

impl Nested {
    fn is(self, inline: &Inline) -> bool {
        matches!(
            (self, inline),
            (Nested::Strong, Inline::Strong(_)) | (Nested::Emph, Inline::Emph(_))
        )
    }

    /// Whether `inline` is this kind or holds it through strong and emphasis.
    fn within(self, inline: &Inline) -> bool {
        match inline {
            Inline::Strong(inner) | Inline::Emph(inner) => {
                self.is(inline) || inner.iter().any(|inline| self.within(inline))
            }
            _ => false,
        }
    }
}

/// Closes formatting before trailing whitespace: `**a** y`. Pandoc does the
/// same with a trailing hard break, `**a +**`, but Asciidoctor only sees
/// ` +` at the end of a line, so native mode keeps the break inside.
/// The edges of the body of a format with mark `mark` in the form `form`.
fn inside(marks: Marks, order: u8, mark: char, form: Form) -> Around {
    match marks {
        Marks::Native(around) => around.inside(order, mark, form),
        Marks::Pandoc(_) => Around::default(),
    }
}

const STRONG: Kind = Kind {
    order: marks::STRONG,
    mark: '*',
    role: false,
};
const EMPH: Kind = Kind {
    order: marks::EMPH,
    mark: '_',
    role: false,
};

/// Writes `body` in the marks of `form`. With `delimited`, trailing spaces
/// move out as [`delimit`] does; the value is its `break_inside`.
fn mark_up(form: Form, role: &str, mark: char, body: Doc, delimited: Option<bool>) -> Doc {
    let single = matches!(form, Form::Constrained | Form::Fenced { .. });
    let mark = match (mark, single) {
        ('*', true) => "*",
        ('*', false) => "**",
        ('_', true) => "_",
        ('_', false) => "__",
        (_, true) => "#",
        (_, false) => "##",
    };
    let (before, after) = form.guards();
    let open = weavon_data::concat3(before, role, mark);
    let close = weavon_data::concat2(mark, after);
    // A constrained `#` inside the same mark cannot close at the start of a
    // line, so the break goes after it. A format that holds only the break
    // has nothing to show, and an empty constrained format prints its marks.
    let body = match form {
        Form::Fenced { .. } => match split_hard_breaks(body) {
            Ok((body, hard_break)) if body.is_empty() => return hard_break,
            Ok((body, hard_break)) => {
                return hcat([literal(open), body, literal(close), hard_break]);
            }
            Err(body) => body,
        },
        _ => body,
    };
    match delimited {
        Some(break_inside) => delimit(&open, body, &close, break_inside),
        None => hcat([literal(open), body, literal(close)]),
    }
}

fn delimit(open: &str, body: Doc, close: &str, break_inside: bool) -> Doc {
    let (body, trailing) = chomp_trailing(body);
    if break_inside && trailing == Trailing::Break {
        return hcat([literal(open), body, cr(), literal(close)]);
    }
    let after = match trailing {
        Trailing::Nothing => empty(),
        Trailing::Space => space(),
        Trailing::Break => cr(),
    };
    hcat([literal(open), body, literal(close), after])
}

/// Asciidoctor cannot close a quote at the start of a line, and a quote has
/// no unconstrained form, so the closing mark goes before the trailing hard
/// breaks of `body`.
fn quote_before_breaks(open: &str, body: Doc, close: &str) -> Doc {
    match split_hard_breaks(body) {
        Ok((body, hard_break)) if !body.is_empty() => {
            hcat([literal(open), body, literal(close), hard_break])
        }
        Ok((_, hard_break)) => hcat([literal(open), hard_break, literal(close)]),
        Err(body) => hcat([literal(open), body, literal(close)]),
    }
}

/// Splits the hard breaks off the end of `body`, so that a closing mark can
/// go before them. Returns the body and the breaks, or the body when it does
/// not end in a hard break.
fn split_hard_breaks(body: Doc) -> Result<(Doc, Doc), Doc> {
    let mut rest = body.clone();
    let mut breaks = Vec::new();
    loop {
        let (chomped, trailing) = chomp_trailing(rest.clone());
        if trailing != Trailing::Break {
            break;
        }
        match strip_suffix(chomped, " +") {
            (stripped, true) => {
                rest = stripped;
                breaks.push(hcat([literal(" +"), cr()]));
            }
            (_, false) => break,
        }
    }
    if breaks.is_empty() {
        Err(body)
    } else {
        Ok((rest, hcat(breaks)))
    }
}

/// Replaces spaces with U+00A0, except the space of a ` +` hard break,
/// which Asciidoctor needs to see the break.
fn non_breaking(text: &str) -> String {
    let lines = text.split('\n').map(|line| match line.strip_suffix(" +") {
        Some(words) => weavon_data::concat2(&words.replace(' ', "\u{a0}"), " +"),
        None => line.replace(' ', "\u{a0}"),
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// Pandoc's rule: neighbours pair up from left to right. A pair whose left
/// item does not end in a word separator uses unconstrained markup on both
/// items when the right item does not start with one either. Each item
/// belongs to at most one pair.
fn paired_inlines(inlines: &[Inline]) -> impl Iterator<Item = (&Inline, bool)> {
    let mut rest = inlines;
    let mut pending = None;
    std::iter::from_fn(move || {
        if let Some(item) = pending.take() {
            return Some(item);
        }
        let (first, tail) = rest.split_first()?;
        match tail.split_first() {
            Some((next, after)) if !separates_words(first, true) => {
                let joined = !separates_words(next, false);
                pending = Some((next, joined));
                rest = after;
                Some((first, joined))
            }
            _ => {
                rest = tail;
                Some((first, false))
            }
        }
    })
}

fn separates_words(inline: &Inline, at_end: bool) -> bool {
    match inline {
        Inline::Space | Inline::SoftBreak | Inline::LineBreak => true,
        Inline::Link(_) | Inline::Image(_) => at_end,
        Inline::Str(text) => {
            let mut chars = text.chars();
            let edge = if at_end {
                chars.next_back()
            } else {
                chars.next()
            };
            edge.is_some_and(|ch| {
                let category = general_category_15_1(ch);
                ('\t'..='\r').contains(&ch)
                    || category == GeneralCategory::Space
                    || category.is_punctuation()
            })
        }
        _ => false,
    }
}

fn escape(value: &str, in_link: bool, in_table: bool) -> String {
    let mut output = String::new();
    let mut passthrough = false;
    for ch in value.chars() {
        let special = matches!(
            ch,
            '*' | '_' | '`' | '#' | '{' | '[' | ']' | '<' | '>' | '\\'
        ) || ch == '|' && !in_table;
        if special != passthrough {
            output.push_str("++");
            passthrough = special;
        }
        match ch {
            '+' => output.push_str("{plus}"),
            '|' if in_table => output.push_str("{vbar}"),
            ',' if in_link => output.push_str("&#44;"),
            _ => output.push(ch),
        }
    }
    if passthrough {
        output.push_str("++");
    }
    output
}
