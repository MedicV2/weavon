//! Native mode: the choice between the constrained mark (`_a_`) and the
//! unconstrained mark (`__a__`) of a format.
//!
//! The rule follows the quote substitutions of Asciidoctor 2.0.26
//! (`QUOTE_SUBS` in `lib/asciidoctor.rb`). A constrained mark works only when
//! the character before it is not a word character and not `;`, `:` or `}`,
//! the character after it is not a word character, and the text in it does
//! not start or end with whitespace. Asciidoctor replaces the formats one
//! kind at a time, in a fixed order, so a format that it replaced earlier
//! shows the edge of an HTML tag or a character reference to a later one.
//! An unconstrained mark works everywhere except after the `[text]` of a
//! macro, which Asciidoctor then reads as the role of the format.
//! `tools/asciidoc-grid/grid.py` checks the rule with Asciidoctor.
//!
//! Several formats share `#`. Asciidoctor replaces `##` before `#`, so a
//! `#` format inside a constrained `#` takes the unconstrained mark, and one
//! inside an unconstrained `##` takes the constrained mark, with an empty
//! passthrough where a neighbour would stop it.

use weavon_ast::ucd::{GeneralCategory, general_category_15_1};
use weavon_ast::{Block, Inline, MathType};

/// The place of a format kind in the order of the quote substitutions.
pub(super) const STRONG: u8 = 0;
pub(super) const QUOTE: u8 = 1;
pub(super) const CODE: u8 = 3;
pub(super) const EMPH: u8 = 4;
pub(super) const MARK: u8 = 5;
pub(super) const SCRIPT: u8 = 6;

/// What Asciidoctor sees at one edge of a written inline.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Edge {
    Text(char),
    /// The mark of a format. After Asciidoctor replaces the format, a format
    /// of a later kind sees `done` in place of `mark`. `parent` marks the
    /// edge of the format that holds the item.
    Mark {
        order: u8,
        mark: char,
        done: char,
        parent: bool,
    },
    /// The `]` of a macro with text in its brackets. `guard` is the
    /// character before the `[`.
    Bracket(char),
}

impl Edge {
    pub(super) fn format(order: u8, mark: char, at_end: bool) -> Self {
        let done = match (order == QUOTE, at_end) {
            (true, false) => '&',
            (true, true) => ';',
            (false, false) => '<',
            (false, true) => '>',
        };
        Edge::Mark {
            order,
            mark,
            done,
            parent: false,
        }
    }

    fn parent(self) -> Self {
        match self {
            Edge::Mark {
                order, mark, done, ..
            } => Edge::Mark {
                order,
                mark,
                done,
                parent: true,
            },
            edge => edge,
        }
    }

    fn seen_by(self, order: u8) -> char {
        match self {
            Edge::Text(ch) => ch,
            Edge::Bracket(_) => ']',
            Edge::Mark { order: o, done, .. } if o < order => done,
            Edge::Mark { mark, .. } => mark,
        }
    }
}

/// The edges next to an inline list: the item before its first item and the
/// item after its last item. `None` is the start or end of the text.
#[derive(Clone, Copy, Default)]
pub(super) struct Around {
    pub(super) before: Option<Edge>,
    pub(super) after: Option<Edge>,
    /// The marks that an enclosing format opens in the unconstrained form,
    /// as bits of [`bit`]. An unconstrained mark inside the same
    /// unconstrained mark closes the outer format.
    open: u8,
    /// The marks that an enclosing format opens in the constrained form. A
    /// constrained mark inside the same constrained mark closes the outer
    /// format, so only the unconstrained mark works there.
    closed: u8,
}

impl Around {
    /// The edges that the first and the last item of a format body see,
    /// when the format has the mark `mark` in the form `form`.
    pub(super) fn inside(self, order: u8, mark: char, form: Form) -> Around {
        let (open, closed) = match form {
            Form::Constrained | Form::Fenced { .. } => (0, bit(mark)),
            Form::Unconstrained | Form::Separated => (bit(mark), 0),
        };
        Around {
            before: Some(Edge::format(order, mark, true).parent()),
            after: Some(Edge::format(order, mark, false).parent()),
            open: self.open | open,
            closed: self.closed | closed,
        }
    }
}

fn bit(mark: char) -> u8 {
    match mark {
        '*' => 1,
        '_' => 2,
        '#' => 4,
        '`' => 8,
        _ => 0,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    Constrained,
    Unconstrained,
    /// Unconstrained after `{empty}`, which ends the `[text]` of a macro or
    /// keeps the mark apart from the same mark of the parent.
    Separated,
    /// Constrained inside an unconstrained `#`, with an empty passthrough
    /// `pass:[]` on each side where the neighbour would stop the mark.
    /// Asciidoctor replaces a passthrough with a character that is not a
    /// word character. A trailing hard break goes after the closing mark.
    Fenced {
        before: bool,
        after: bool,
    },
}

impl Form {
    /// The text before the opening mark and after the closing mark.
    pub(super) fn guards(self) -> (&'static str, &'static str) {
        let fence = |on: bool| if on { "pass:[]" } else { "" };
        match self {
            Form::Separated => ("{empty}", ""),
            Form::Fenced { before, after } => (fence(before), fence(after)),
            Form::Constrained | Form::Unconstrained => ("", ""),
        }
    }
}

/// A format kind: its place in the order and its mark character.
#[derive(Clone, Copy)]
pub(super) struct Kind {
    pub(super) order: u8,
    pub(super) mark: char,
    /// The format starts with its own `[role]`, so a macro before it
    /// cannot give it one.
    pub(super) role: bool,
}

/// Selects the form that Asciidoctor reads as `kind`, the shorter one when
/// both work.
pub(super) fn form(kind: Kind, around: Around, body: Body) -> Form {
    let Kind { order, mark, role } = kind;
    let breaks = |ch: char| {
        is_word(ch)
            || matches!(ch, ';' | ':' | '}' | '&')
            || mark == '`' && matches!(ch, '"' | '\'' | '`')
    };
    // Highlight, spans, strikeout, underline and small caps all use `#`, so
    // different formats nest in the same mark. The mark of a `#` parent runs
    // into this mark, as in `###`, so it stops the constrained form like a
    // word character. Asciidoctor cannot nest the other marks in the same
    // kind, so the edge of such a parent does not count.
    let hash = mark == '#';
    let is_parent = |edge: Option<Edge>| match edge {
        Some(Edge::Mark {
            parent: true,
            mark: m,
            ..
        }) => m == mark,
        _ => false,
    };
    let parent = |edge: Option<Edge>| hash && is_parent(edge);
    let own = |edge: Option<Edge>| if !hash && is_parent(edge) { None } else { edge };
    let before = match own(around.before) {
        None => true,
        Some(Edge::Bracket(guard)) if !role => breaks(guard),
        Some(edge) => {
            let ch = edge.seen_by(order);
            !breaks(ch) && ch != mark
        }
    };
    let after = if body.moved {
        Some(Edge::Text(' '))
    } else {
        own(around.after)
    };
    let after = after.is_none_or(|edge| {
        let ch = edge.seen_by(order);
        !(is_word(ch) || ch == mark || mark == '`' && matches!(ch, '"' | '\''))
    });
    // `\S` of Ruby: only ASCII whitespace is a space.
    let content = [body.first, body.last].into_iter().flatten().all(|edge| {
        let ch = edge.seen_by(order);
        !matches!(ch, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
    });
    // Inside the same unconstrained mark only the constrained mark works. In
    // a `#` parent, its own `[role]` keeps it apart from the parent mark.
    if around.open & bit(mark) != 0 {
        if !hash {
            return Form::Constrained;
        }
        let before = before || role && parent(around.before);
        return Form::Fenced {
            before: !before,
            after: !after,
        };
    }
    let nested = hash && around.closed & bit(mark) != 0;
    let bracket = matches!(around.before, Some(Edge::Bracket(_)));
    if before && after && content && !nested {
        Form::Constrained
    } else if !role && (bracket || parent(around.before)) {
        Form::Separated
    } else {
        Form::Unconstrained
    }
}

/// The edges of the first and the last written item of a format body.
#[derive(Clone, Copy)]
pub(super) struct Body {
    pub(super) first: Option<Edge>,
    pub(super) last: Option<Edge>,
    /// The writer moves trailing spaces of the body out of the format.
    pub(super) moved: bool,
}

/// True when the `[text]` of a macro ends right before the format.
pub(super) fn after_bracket(around: Around) -> bool {
    matches!(around.before, Some(Edge::Bracket(_)))
}

/// `\p{Word}` of Ruby, or a wider set: a wider set only selects the
/// unconstrained form more often.
fn is_word(ch: char) -> bool {
    ch.is_alphanumeric()
        || matches!(ch, '\u{200c}' | '\u{200d}')
        || matches!(
            general_category_15_1(ch),
            GeneralCategory::NonSpacingMark
                | GeneralCategory::SpacingCombiningMark
                | GeneralCategory::EnclosingMark
                | GeneralCategory::ConnectorPunctuation
        )
}

/// Settings that change the written edges of an inline.
#[derive(Clone, Copy)]
pub(super) struct Edges {
    pub(super) in_link: bool,
    pub(super) in_table: bool,
}

impl Edges {
    /// The edges of the first and the last written item of `inlines`.
    /// With `chomped`, the last edge skips trailing spaces, which the
    /// writer moves out of the format.
    pub(super) fn of(self, inlines: &[Inline], chomped: bool) -> Body {
        let first = inlines.iter().find_map(|item| self.edge(item, false));
        // The body moves its trailing spaces out, with the trailing spaces
        // that its last format moved out.
        let last = inlines
            .iter()
            .rev()
            .skip_while(|item| chomped && matches!(item, Inline::Space | Inline::SoftBreak))
            .find_map(|item| {
                if chomped {
                    self.mark_edge(item, true)
                } else {
                    self.edge(item, true)
                }
            });
        let moved = chomped && ends_in_space(inlines);
        Body { first, last, moved }
    }

    /// The edges of each item of `inlines`, each with the edges of its
    /// written neighbours. An item that writes nothing is skipped.
    pub(super) fn around(self, inlines: &[Inline], outer: Around) -> Vec<Around> {
        let mut out = vec![outer; inlines.len()];
        let mut before = outer.before;
        for (item, slot) in inlines.iter().zip(out.iter_mut()) {
            slot.before = before;
            before = self.edge(item, true).or(before);
        }
        let mut after = outer.after;
        for (item, slot) in inlines.iter().zip(out.iter_mut()).rev() {
            slot.after = after;
            after = self.edge(item, false).or(after);
        }
        out
    }

    pub(super) fn edge(self, inline: &Inline, at_end: bool) -> Option<Edge> {
        if at_end && moves_space(inline) {
            Some(Edge::Text(' '))
        } else {
            self.mark_edge(inline, at_end)
        }
    }

    /// The edge of `inline` before the writer moves trailing spaces out.
    fn mark_edge(self, inline: &Inline, at_end: bool) -> Option<Edge> {
        let format = |order, mark| Some(Edge::format(order, mark, at_end));
        let pick = |open, close| if at_end { close } else { open };
        let text = |value: &str| {
            let ch = if at_end {
                value.chars().next_back()
            } else {
                value.chars().next()
            }?;
            Some(Edge::Text(self.escaped(ch, at_end)))
        };
        let bracket = |guard: Option<char>, empty: bool| {
            Some(match (at_end, empty) {
                (true, false) => Edge::Bracket(guard.unwrap_or('\u{97}')),
                (true, true) => Edge::Text(']'),
                (false, _) => Edge::Text('a'),
            })
        };
        match inline {
            Inline::Str(value) => text(value),
            Inline::Space | Inline::SoftBreak => Some(Edge::Text(' ')),
            Inline::LineBreak => Some(Edge::Text(pick(' ', '\n'))),
            Inline::Strong(_) => format(STRONG, '*'),
            Inline::Emph(body) => match body.as_slice() {
                [Inline::Strong(_)] => format(STRONG, '*'),
                _ => format(EMPH, '_'),
            },
            Inline::Code(_) => format(CODE, '`'),
            Inline::Strikeout(_) | Inline::Underline(_) | Inline::SmallCaps(_) => {
                format(MARK, pick('[', '#'))
            }
            Inline::Superscript(body) if at_end && ends_in_break(body) => Some(Edge::Text('\n')),
            Inline::Subscript(body) if at_end && ends_in_break(body) => Some(Edge::Text('\n')),
            Inline::Quoted(_, body) if at_end && ends_in_break(body) => Some(Edge::Text('\n')),
            Inline::Superscript(_) => format(SCRIPT, '^'),
            Inline::Subscript(_) => format(SCRIPT + 1, '~'),
            Inline::Quoted(..) => format(QUOTE, pick('"', '"')),
            Inline::Cite(b) => self.side(&b.1, at_end),
            Inline::Span(b) => {
                let (attr, body) = &**b;
                if attr.id.is_empty() && attr.classes.is_empty() {
                    self.side(body, at_end)
                } else if body.is_empty() {
                    Some(Edge::Text(pick('[', ']')))
                } else if attr.id.is_empty() && attr.classes == ["mark"] {
                    format(MARK, '#')
                } else {
                    format(MARK, pick('[', '#'))
                }
            }
            // `latexmath:[...]` is a passthrough, which Asciidoctor replaces
            // with a control character before the quote substitutions.
            Inline::Math(MathType::InlineMath, _) => Some(Edge::Text('\u{96}')),
            Inline::Math(MathType::DisplayMath, _) => Some(Edge::Text('\n')),
            Inline::RawInline(b) if b.0.0.eq_ignore_ascii_case("asciidoc") => {
                let ch = if at_end {
                    b.1.chars().next_back()
                } else {
                    b.1.chars().next()
                }?;
                Some(Edge::Text(ch))
            }
            Inline::RawInline(_) => None,
            Inline::Link(b) => {
                let (_, body, target) = &**b;
                let url = target.url.strip_prefix("mailto:").unwrap_or(&target.url);
                let autolink = matches!(body.as_slice(), [Inline::Str(label)] if label == url);
                let explicit = ["--", "__", "[", "]"]
                    .iter()
                    .any(|s| target.url.contains(s));
                if autolink && !explicit {
                    return text(url);
                }
                // `link:++url++[` hides the URL in a passthrough.
                let guard = if explicit {
                    None
                } else {
                    target.url.chars().next_back()
                };
                bracket(guard, autolink || body.is_empty())
            }
            Inline::Image(b) => {
                let (_, body, target) = &**b;
                bracket(target.url.chars().next_back(), body.is_empty())
            }
            Inline::Note(blocks) => match blocks.as_slice() {
                [Block::Para(body) | Block::Plain(body)] => bracket(Some(':'), body.is_empty()),
                _ => Some(Edge::Text(pick('f', ']'))),
            },
        }
    }

    /// The first or the last edge of `inlines`, as [`Self::of`] finds it.
    /// Finding only one edge keeps nested spans linear.
    fn side(self, inlines: &[Inline], at_end: bool) -> Option<Edge> {
        if at_end {
            inlines.iter().rev().find_map(|item| self.edge(item, true))
        } else {
            inlines.iter().find_map(|item| self.edge(item, false))
        }
    }

    /// The character that `escape` writes for `ch` at one edge of a text.
    pub(super) fn escaped(self, ch: char, at_end: bool) -> char {
        let passthrough = matches!(
            ch,
            '*' | '_' | '`' | '#' | '{' | '[' | ']' | '<' | '>' | '\\'
        ) || ch == '|' && !self.in_table;
        match ch {
            // Asciidoctor replaces a passthrough with control characters.
            _ if passthrough => '\u{96}',
            '+' | '|' => {
                if at_end {
                    '}'
                } else {
                    '{'
                }
            }
            ',' if self.in_link => {
                if at_end {
                    ';'
                } else {
                    '&'
                }
            }
            _ => ch,
        }
    }
}

/// True when the writer moves a trailing hard break out of `body`, as it does
/// for a quote, a superscript and a subscript in native mode, so that the
/// format ends in a line break.
fn ends_in_break(body: &[Inline]) -> bool {
    match body
        .iter()
        .rev()
        .find(|item| !matches!(item, Inline::Space | Inline::SoftBreak))
    {
        Some(Inline::LineBreak) => true,
        Some(Inline::Quoted(_, inner) | Inline::Superscript(inner) | Inline::Subscript(inner)) => {
            ends_in_break(inner)
        }
        _ => false,
    }
}

/// True when the writer moves a trailing space out of `body`.
fn ends_in_space(body: &[Inline]) -> bool {
    body.last()
        .is_some_and(|item| matches!(item, Inline::Space | Inline::SoftBreak) || moves_space(item))
}

/// True when `inline` is a format that writes its trailing space after its
/// closing mark.
fn moves_space(inline: &Inline) -> bool {
    match inline {
        Inline::Strong(body)
        | Inline::Emph(body)
        | Inline::Strikeout(body)
        | Inline::Underline(body)
        | Inline::SmallCaps(body) => ends_in_space(body),
        _ => false,
    }
}
