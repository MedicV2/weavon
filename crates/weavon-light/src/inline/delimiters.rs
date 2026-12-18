use crate::CrateResult as Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Block, Inline};
use weavon_core::Extension;
use weavon_core::shared::IntoText as _;

use super::{
    KIND_COUNT, Mark, Matches, Opener, Parser, Token, inline_attributes, markup_space, push,
    t2t_macro, trim, words,
};
use crate::{Format, check_depth};

struct TokenScan<'t> {
    text: &'t str,
    look: Matches,
    tokens: Vec<Token<'t>>,
    stack: Vec<Opener>,
    bottom: [Option<usize>; KIND_COUNT],
    closed: Option<Vec<(usize, usize)>>,
}

impl Parser<'_> {
    pub(crate) fn parse(&mut self, text: &str, depth: usize) -> Result<Vec<Inline>> {
        let mut xs = self.parse_unresolved(text, depth, true)?;
        self.resolve_notes(&mut xs, depth)?;
        Ok(xs)
    }

    pub(super) fn parse_unresolved(
        &mut self,
        text: &str,
        depth: usize,
        autolinks: bool,
    ) -> Result<Vec<Inline>> {
        check_depth(depth, self.limit)?;
        let closed = self.closed.take();
        if let Some(out) = self.plain_text(text) {
            return Ok(out);
        }
        let mut state = TokenScan {
            text,
            look: Matches::new(text, self.format),
            tokens: Vec::new(),
            stack: Vec::new(),
            // Each marker indexes its most recent opener. A close removes openers above it once.
            bottom: [None; KIND_COUNT],
            closed,
        };
        let mut pos = 0;
        let mut prev = None;
        while let Some((prefix, rest)) = text.split_at_checked(pos)
            && let Some(ch) = rest.chars().next()
        {
            if self.format == Format::T2t
                && let Some((name, len)) = t2t_macro(rest)
                && name.bytes().any(|byte| byte.is_ascii_uppercase())
            {
                pos += len;
                continue;
            }
            let width = ch.len_utf8();
            let boundary = if self.format == Format::T2t
                && ch == '['
                && matches!(
                    state.tokens.last(),
                    Some(Token::Node(Inline::Link(..) | Inline::Image(..)))
                ) {
                None
            } else {
                prev
            };
            match self.atom(
                text,
                pos,
                boundary,
                &mut state.look,
                depth,
                autolinks && state.stack.is_empty(),
            )? {
                Some((end, x)) => {
                    if let Some(closed) = state.closed.as_mut() {
                        closed.push((pos, end));
                    }
                    if self.format == Format::T2t
                        && ch == '"'
                        && let Inline::Str(raw) = x
                    {
                        state
                            .tokens
                            .extend(words(&raw).into_iter().map(Token::Node));
                    } else if self.format == Format::Muse
                        && rest.starts_with("<verbatim>")
                        && let Inline::Str(raw) = x
                    {
                        let next = text.get(end..).and_then(|tail| tail.chars().next());
                        self.verbatim_words(&raw, next, &mut state.tokens);
                    } else {
                        state.tokens.push(Token::Node(x));
                    }
                    pos = end;
                }
                None => {
                    if let Some(end) = self.delimiter_token(&mut state, rest, ch, pos, prev, depth)
                    {
                        pos = end;
                    } else if self.space(ch)
                        && (!matches!(self.format, Format::T2t)
                            || ch != '\t'
                            || prev.is_some_and(|c| "|-+:*".contains(c)))
                    {
                        let end = rest.find(|c: char| !self.space(c)).unwrap_or(rest.len());
                        let x = if rest.get(..end).is_some_and(|spaces| spaces.contains('\n')) {
                            if self.format == Format::Textile {
                                Inline::LineBreak
                            } else {
                                Inline::SoftBreak
                            }
                        } else {
                            Inline::Space
                        };
                        let x = if self.smart() && matches!(x, Inline::Space) && prev == Some('.') {
                            let word = prefix
                                .rsplit_once(char::is_whitespace)
                                .map_or(prefix, |(_, word)| word);
                            if word.ends_with('.')
                                && crate::read::is_abbreviation(word, self.options)
                            {
                                Inline::Str(weavon_core::shared::text_from("\u{a0}"))
                            } else {
                                x
                            }
                        } else {
                            x
                        };
                        state.tokens.push(Token::Node(x));
                        pos += end;
                    } else {
                        if let Some(Token::Text(previous)) = state.tokens.last_mut() {
                            let start = pos - previous.len();
                            *previous = weavon_core::shared::str_range(text, start, pos + width);
                        } else {
                            state
                                .tokens
                                .push(Token::Text(weavon_core::shared::str_to(rest, width)));
                        }
                        pos += width;
                    }
                }
            }
            prev = text
                .get(..pos)
                .and_then(|prefix| prefix.chars().next_back());
        }
        if let Some(scan) = self.scan.as_mut().filter(|_| depth == 0)
            && self.format == Format::Muse
        {
            scan.class = state
                .stack
                .iter()
                .find(|opener| opener.kind == MUSE_CLASS)
                .map(|opener| opener.at);
        }
        let out = self.nest_tokens(state.tokens, depth)?;
        self.closed = state.closed;
        Ok(out)
    }

    fn plain_text(&self, text: &str) -> Option<Vec<Inline>> {
        let textile = self.format == Format::Textile;
        let t2t = self.format == Format::T2t;
        // These characters cannot start inline markup in these formats.
        if (textile || t2t)
            && text.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b' ' | b'\r' | b'\n')
                    || textile && matches!(byte, b'|' | b'\t')
                    || t2t && (byte.is_ascii_uppercase() || matches!(byte, b'(' | b')'))
            })
        {
            let mut out = Vec::new();
            let mut end = 0;
            let mut offset = 0;
            for token in text.split_inclusive(|ch: char| ch.is_ascii_whitespace()) {
                let start = offset;
                offset += token.len();
                let word = token.trim_ascii_end();
                if word.is_empty() {
                    continue;
                }
                if end > 0 {
                    out.push(
                        if !weavon_core::shared::str_range(text, end, start).contains('\n') {
                            Inline::Space
                        } else if textile {
                            Inline::LineBreak
                        } else {
                            Inline::SoftBreak
                        },
                    );
                }
                out.push(Inline::Str(weavon_core::shared::text_from(word)));
                end = start + word.len();
            }
            return Some(out);
        }
        None
    }

    fn delimiter_token<'t>(
        &mut self,
        state: &mut TokenScan<'t>,
        rest: &'t str,
        ch: char,
        mut pos: usize,
        prev: Option<char>,
        depth: usize,
    ) -> Option<usize> {
        let text = state.text;
        let TokenScan {
            look,
            tokens,
            stack,
            bottom,
            closed,
            ..
        } = state;
        let bracket = self.format == Format::Textile && rest.starts_with('[');
        let inner = rest
            .strip_prefix('[')
            .filter(|_| bracket)
            .map_or(rest, |tail| tail.trim_start_matches([' ', '\t']));
        let bracket_size = rest.len() - inner.len();
        let (mark, kind, size) = self.marker(inner)?;
        let after = inner.get(size..)?;
        let bracket_close = self.format == Format::Textile && after.starts_with(']');
        let next = after.chars().next();
        let html_close = inner.starts_with("</");
        let extra = if self.format == Format::T2t {
            after.bytes().take_while(|&c| c == ch as u8).count()
        } else {
            0
        };
        let can_close = (html_close
            || extra > 0
            || !inner.starts_with('<') && prev.is_some_and(|c| !self.space(c)))
            && (self.format != Format::Textile
                || if matches!(mark, Mark::Span) {
                    bracket_close || next.is_none_or(char::is_whitespace)
                } else {
                    !next.is_some_and(char::is_alphanumeric)
                });
        let bracket_kind = kind + KIND_COUNT / 2;
        let close_kind = if bracket_close && bottom.at(bracket_kind).is_some() {
            bracket_kind
        } else {
            kind
        };
        let opener = if !bracket && can_close {
            bottom
                .at(close_kind)
                .filter(|&index: &usize| stack.at(index).start < pos)
        } else {
            None
        };
        if let Some(index) = opener {
            let opening = stack.at(index).index;
            if let Some(closed) = closed.as_mut() {
                closed.push((stack.at(index).start, pos));
            }
            if let Some(scan) = self.scan.as_mut().filter(|_| depth == 0)
                && self.format == Format::Muse
                && stack.at(index).kind == MUSE_CLASS
            {
                scan.pairs.push((stack.at(index).at, pos + size));
            }
            let mut attr = Attr::default();
            while stack.len() > index {
                if let Some(item) = stack.pop() {
                    *bottom.at_mut(item.kind) = item.previous;
                    attr = item.attr;
                }
            }
            if extra > 0 {
                tokens.push(Token::Text(weavon_core::shared::str_range(
                    text,
                    pos,
                    pos + extra,
                )));
            }
            let end = tokens.len();
            *tokens.at_mut(opening) = Token::Open {
                mark,
                attr: Box::new(attr),
                end,
            };
            tokens.push(Token::Close);
            pos += size + extra + usize::from(close_kind == bracket_kind);
        } else {
            let start = pos + size + bracket_size;
            let (attr, body) = if self.format == Format::Textile {
                let (attr, body) = inline_attributes(text, start, look);
                if body.starts_with(char::is_whitespace) {
                    (Attr::default(), after)
                } else {
                    (attr, body)
                }
            } else if let Some((attr, _)) =
                muse_class_open(inner).filter(|_| self.format == Format::Muse)
            {
                (attr, after)
            } else {
                (Attr::default(), after)
            };
            let muse_word = self.format == Format::Muse
                && inner.starts_with('*')
                && (prev.is_some_and(char::is_alphanumeric)
                    || next.is_some_and(|c| ")]}>".contains(c)));
            let allowed = !html_close
                && !muse_word
                && (self.format != Format::T2t || bottom.at(kind).is_none())
                && (self.format != Format::Opml || prev.is_none_or(markup_space))
                && (bracket
                    || self.format != Format::Textile
                    || !prev.is_some_and(char::is_alphanumeric))
                && body
                    .chars()
                    .next()
                    .is_some_and(|c| !c.is_whitespace() || bracket);
            let kind = if bracket { bracket_kind } else { kind };
            let end = if allowed && (attr.is_empty() || !body.starts_with(char::is_whitespace)) {
                start + after.len() - body.len()
            } else {
                start
            };
            if allowed {
                let previous = bottom.copy_at(kind);
                bottom[kind] = Some(stack.len());
                stack.push(Opener {
                    kind,
                    index: tokens.len(),
                    previous,
                    at: pos,
                    start: end,
                    attr,
                });
            }
            if allowed && bracket_size > 1 {
                tokens.push(Token::Node(Inline::Space));
                if let Some(opener) = stack.last_mut() {
                    opener.index += 1;
                }
            }
            if self.smart() && matches!(mark, Mark::Single | Mark::Double) && !allowed {
                tokens.push(Token::Node(Inline::Str(
                    if ch == '\'' {
                        "’"
                    } else if self.format == Format::Opml {
                        if matches!(prev, Some('.' | '-' | '/')) {
                            "“"
                        } else {
                            "”"
                        }
                    } else {
                        "\""
                    }
                    .into_text(),
                )));
            } else {
                tokens.push(Token::Marker(weavon_core::shared::str_range(
                    text, pos, end,
                )));
            }
            pos = end;
        }
        Some(pos)
    }

    fn nest_tokens(&self, tokens: Vec<Token<'_>>, depth: usize) -> Result<Vec<Inline>> {
        let mut frames: Vec<(Mark, Attr, usize, Vec<Inline>)> = Vec::new();
        let mut out = Vec::new();
        for (index, token) in tokens.into_iter().enumerate() {
            let xs = frames.last_mut().map_or(&mut out, |frame| &mut frame.3);
            match token {
                Token::Text(s) | Token::Marker(s) => push(
                    xs,
                    Inline::Str(if self.smart() && s == "'" {
                        weavon_core::shared::text_from("’")
                    } else if self.smart() && self.format == Format::Opml && s == "\"" {
                        weavon_core::shared::text_from("“")
                    } else {
                        weavon_core::shared::text_from(s)
                    }),
                ),
                Token::Node(x) => push(xs, x),
                Token::Open { mark, attr, end } => {
                    check_depth(depth.saturating_add(frames.len() + 1), self.limit)?;
                    frames.push((mark, *attr, end, Vec::new()));
                }
                Token::Close => {
                    if let Some((mark, attr, end, mut children)) = frames.pop() {
                        debug_assert_eq!(index, end);
                        trim(&mut children, self.format);
                        let xs = frames.last_mut().map_or(&mut out, |frame| &mut frame.3);
                        push(xs, mark.wrap(attr, children));
                    }
                }
            }
        }
        trim(&mut out, self.format);
        Ok(out)
    }

    /// Returns the byte ranges of `text` that closed inline markup covers at
    /// the top level, as [`Parser::parse`] reads the text.
    pub(crate) fn closed_ranges(&mut self, text: &str, depth: usize) -> Vec<(usize, usize)> {
        self.closed = Some(Vec::new());
        let parsed = self.parse_unresolved(text, depth, true);
        let closed = self.closed.take().unwrap_or_default();
        if parsed.is_ok() { closed } else { Vec::new() }
    }

    fn resolve_notes(&mut self, xs: &mut [Inline], depth: usize) -> Result<()> {
        // Note references contain a temporary raw block with the definition key.
        enum Work<'a, 'n> {
            Inline(&'a mut Inline, usize),
            Leave(&'n str),
        }
        let mut work = xs
            .iter_mut()
            .rev()
            .map(|x| Work::Inline(x, depth))
            .collect::<Vec<_>>();
        while let Some(event) = work.pop() {
            let (x, depth) = match event {
                Work::Leave(id) => {
                    if let Some(pos) = self.active.iter().position(|&item| item == id) {
                        self.active.swap_remove(pos);
                    }
                    continue;
                }
                Work::Inline(x, depth) => (x, depth),
            };
            check_depth(depth, self.limit)?;
            let note = if let Inline::Note(blocks) = &*x
                && let [Block::RawBlock(b)] = blocks.as_slice()
            {
                let (_, id) = &**b;
                self.notes
                    .get_key_value(id.as_str())
                    .map(|(&id, &body)| (id, body))
            } else {
                None
            };
            if let Some((id, body)) = note {
                if self.active.contains(&id) {
                    *x = Inline::Str(if self.format == Format::Muse {
                        weavon_core::shared::text_from(id)
                    } else {
                        weavon_core::shared::text_owned(weavon_data::concat3("[", id, "]"))
                    });
                    continue;
                }
                self.active.push(id);
                let next = depth + 1;
                check_depth(next, self.limit)?;
                self.budget = self
                    .budget
                    .checked_sub(body.len().max(1))
                    .ok_or_else(|| crate::app_err("Expanded notes are too large."))?;
                let mut paragraphs = Vec::new();
                if self.format == Format::Muse {
                    let outer = self.anchor_depth.replace(next);
                    let mut start = 0;
                    let mut offset = 0;
                    for line in body.split_inclusive('\n').chain(std::iter::once("")) {
                        if line.trim().is_empty() {
                            let text = body.get(start..offset).unwrap_or_default().trim_end();
                            if !text.is_empty() {
                                paragraphs
                                    .push(Block::Para(self.parse_unresolved(text, next, true)?));
                            }
                            start = offset + line.len();
                        }
                        offset += line.len();
                    }
                    self.anchor_depth = outer;
                } else {
                    paragraphs.push(Block::Para(self.parse_unresolved(body, next, true)?));
                }
                *x = Inline::Note(paragraphs);
                work.push(Work::Leave(id));
            }
            let xs = match x {
                Inline::Note(blocks) => {
                    for block in blocks.iter_mut().rev() {
                        if let Block::Para(xs) = block {
                            work.extend(xs.iter_mut().rev().map(|x| Work::Inline(x, depth + 1)));
                        }
                    }
                    continue;
                }
                Inline::Emph(xs)
                | Inline::Strong(xs)
                | Inline::Underline(xs)
                | Inline::Strikeout(xs)
                | Inline::Superscript(xs)
                | Inline::Subscript(xs)
                | Inline::SmallCaps(xs)
                | Inline::Quoted(_, xs) => xs,
                Inline::Cite(b) => {
                    let (_, xs) = &mut **b;
                    xs
                }
                Inline::Span(b) => {
                    let (_, xs) = &mut **b;
                    xs
                }
                Inline::Link(b) | Inline::Image(b) => {
                    let (_, xs, _) = &mut **b;
                    xs
                }
                _ => continue,
            };
            work.extend(xs.iter_mut().rev().map(|x| Work::Inline(x, depth + 1)));
        }
        Ok(())
    }

    pub(super) fn smart(&self) -> bool {
        matches!(self.format, Format::Textile | Format::Opml)
            && self.options.extensions.contains(Extension::Smart)
    }

    fn marker(&self, rest: &str) -> Option<(Mark, usize, usize)> {
        use Mark::*;
        if self.format == Format::Muse
            && let Some((_, size)) = muse_class_open(rest)
        {
            return Some((Span, MUSE_CLASS, size));
        }
        let markers: &[(&str, Mark)] = match self.format {
            Format::Textile => &[
                ("**", Strong),
                ("__", Emph),
                ("??", Cite),
                ("*", Strong),
                ("_", Emph),
                ("+", Underline),
                ("-", Strike),
                ("^", Sup),
                ("~", Sub),
                ("%", Span),
                ("'", Single),
                ("\"", Double),
            ],
            Format::Muse => &[
                ("***", StrongEmph),
                ("**", Strong),
                ("*", Emph),
                ("<strong>", Strong),
                ("<em>", Emph),
                ("<del>", Strike),
                ("<sup>", Sup),
                ("<sub>", Sub),
                ("<sc>", SmallCaps),
                ("<verbatim>", Verbatim),
                ("<class>", Span),
            ],
            Format::T2t => &[
                ("**", Strong),
                ("//", Emph),
                ("__", Underline),
                ("--", Strike),
            ],
            Format::Haddock => &[("__", Strong), ("/", Emph)],
            Format::Opml => &[("'", Single), ("\"", Double)],
            _ => &[],
        };
        markers
            .iter()
            .enumerate()
            .find_map(|(index, (prefix, mark))| {
                if matches!(mark, Single | Double) && !self.smart() {
                    return None;
                }
                if rest.starts_with(prefix) {
                    Some((*mark, index, prefix.len()))
                } else if let Some(tail) = prefix.strip_prefix('<')
                    && rest
                        .strip_prefix("</")
                        .is_some_and(|rest| rest.starts_with(tail))
                {
                    Some((*mark, index, prefix.len() + 1))
                } else {
                    None
                }
            })
    }

    /// Adds the text of a Muse `<verbatim>` tag as words. A run of white
    /// space is one space, or a soft break when it has a line break, and it
    /// joins the white space next to the tag.
    fn verbatim_words(&self, raw: &str, next: Option<char>, tokens: &mut Vec<Token<'_>>) {
        let spaced = |token: Option<&Token>| {
            matches!(token, Some(Token::Node(Inline::Space | Inline::SoftBreak)))
        };
        let next_space = next.is_some_and(|ch| self.space(ch));
        let mut words = Vec::new();
        let mut rest = raw;
        while let Some(ch) = rest.chars().next() {
            let end = if self.space(ch) {
                rest.find(|c: char| !self.space(c)).unwrap_or(rest.len())
            } else {
                rest.find(|c: char| self.space(c)).unwrap_or(rest.len())
            };
            let (run, tail) = rest.split_at(end);
            words.push(Token::Node(if !self.space(ch) {
                Inline::Str(weavon_core::shared::text_from(run))
            } else if run.contains('\n') {
                Inline::SoftBreak
            } else {
                Inline::Space
            }));
            rest = tail;
        }
        if words.is_empty() && next_space && spaced(tokens.last()) {
            tokens.pop();
        }
        if spaced(words.first()) && (spaced(tokens.last()) || tokens.is_empty()) {
            words.remove(0);
        }
        if spaced(words.last()) && next_space {
            words.pop();
        }
        tokens.extend(words);
    }

    /// Muse white space is a space, a tab or a line break.
    fn space(&self, ch: char) -> bool {
        if self.format == Format::Muse {
            matches!(ch, ' ' | '\t' | '\n' | '\r')
        } else {
            markup_space(ch)
        }
    }
}

/// The marker index of the Muse `<class>` tag.
const MUSE_CLASS: usize = 10;

/// Reads a Muse `<class>` opening tag. Each attribute is one space, a name,
/// and a value in double quotes. The words of the `name` attribute are the
/// classes. Returns the attributes and the length of the tag.
fn muse_class_open(text: &str) -> Option<(Attr, usize)> {
    let mut rest = text.strip_prefix("<class")?;
    let mut classes = Vec::new();
    while let Some(attribute) = rest.strip_prefix(' ') {
        let (key, value) = attribute.split_once("=\"")?;
        if key.is_empty()
            || !key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return None;
        }
        let (value, tail) = value.split_once('"')?;
        if key == "name" {
            classes = value
                .split_whitespace()
                .map(weavon_core::shared::text_from)
                .collect();
        }
        rest = tail;
    }
    rest.strip_prefix('>')?;
    Some((Attr::new("", classes, vec![]), text.len() - rest.len() + 1))
}
