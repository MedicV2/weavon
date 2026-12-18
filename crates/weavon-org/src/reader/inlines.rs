mod entities;
mod index;
mod latex;
mod links;

use crate::CrateResult as Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Format, Inline, QuoteType, Target, Text};
use weavon_core::{Error, Extension};

use self::index::{Index, pre_char};
use self::latex::latex_math;
use self::links::{bare_uri, org_ref_citation, standard_uri, valid_target};
use super::{Footnote, Parser};

fn inline_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n')
}

impl Parser<'_> {
    pub(super) fn inlines(&mut self, text: &str, depth: usize) -> Result<Vec<Inline>> {
        self.inlines_before(text, None, depth)
    }

    fn inlines_before(
        &mut self,
        text: &str,
        following: Option<char>,
        depth: usize,
    ) -> Result<Vec<Inline>> {
        self.check_depth(depth)?;
        let following = text
            .chars()
            .next_back()
            .filter(|&c| inline_space(c))
            .or(following);
        let text = text.trim_matches(inline_space);
        let index = Index::new(text, following);
        let mut output = Vec::new();
        let mut plain = Text::default();
        let mut cursor = 0;
        let mut seen_pre = false;
        let mut script_end = None;
        while let Some((prefix, tail)) = text.split_at_checked(cursor)
            && let Some(c) = tail.chars().next()
        {
            let after = cursor + c.len_utf8();
            let previous = prefix.chars().next_back();
            let pre = previous.is_none_or(pre_char);
            let recognized = if inline_space(c) {
                let mut end = after;
                while next(text, end).is_some_and(inline_space) {
                    end += next(text, end).map_or(0, char::len_utf8);
                }
                let newline = text
                    .get(cursor..end)
                    .is_some_and(|space| space.contains('\n'));
                let before = previous.is_some_and(east_asian);
                let after = next(text, end).is_some_and(east_asian);
                let item = if newline && self.setting("\\n", "nil") == "t" {
                    Some(Inline::LineBreak)
                } else if newline
                    && !(before && after && self.enabled(Extension::EastAsianLineBreaks))
                {
                    Some(Inline::SoftBreak)
                } else if newline {
                    None
                } else {
                    Some(Inline::Space)
                };
                Some((end, item.map_or(TokenItem::Skip, TokenItem::Inline)))
            } else {
                self.inline_token(
                    text,
                    &index,
                    cursor,
                    previous,
                    pre || !seen_pre,
                    script_end != Some(cursor),
                    depth,
                )?
            };
            if let Some((end, item)) = recognized {
                if matches!(item, TokenItem::Inline(Inline::LineBreak)) {
                    flush(&mut plain, &mut output);
                    while matches!(output.last(), Some(Inline::Space)) {
                        output.pop();
                    }
                }
                match item {
                    TokenItem::Inline(Inline::Str(s)) => plain.push_str(&s),
                    TokenItem::Inline(Inline::Span(b)) if b.0.is_empty() => {
                        let (_, expanded) = *b;
                        for inline in expanded {
                            if let Inline::Str(text) = inline {
                                plain.push_str(&text);
                            } else {
                                flush(&mut plain, &mut output);
                                output.push(inline);
                            }
                        }
                    }
                    TokenItem::Latex(atoms, suffix) => {
                        flush(&mut plain, &mut output);
                        output.extend(atoms);
                        plain.push_str(suffix);
                    }
                    item => {
                        flush(&mut plain, &mut output);
                        if let TokenItem::Inline(item) = item {
                            if matches!(item, Inline::Space)
                                && matches!(
                                    output.last(),
                                    None | Some(
                                        Inline::Space | Inline::SoftBreak | Inline::LineBreak
                                    )
                                )
                            {
                                cursor = end;
                                continue;
                            }
                            if matches!(item, Inline::Subscript(_) | Inline::Superscript(_)) {
                                script_end = Some(end);
                            }
                            output.push(item);
                        }
                    }
                }
                seen_pre |= text
                    .get(cursor..end)
                    .is_some_and(|span| span.chars().any(pre_char));
                cursor = end;
                continue;
            }
            seen_pre |= pre_char(c);
            plain.push(c);
            cursor = after;
        }
        flush(&mut plain, &mut output);
        while matches!(output.last(), Some(Inline::Space | Inline::SoftBreak)) {
            output.pop();
        }
        Ok(output)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the text, its index, the position and the context flags are separate inputs"
    )]
    fn inline_token(
        &mut self,
        text: &str,
        index: &Index,
        pos: usize,
        previous: Option<char>,
        can_open: bool,
        script_allowed: bool,
        depth: usize,
    ) -> Result<Token> {
        let Some(tail) = text.get(pos..) else {
            return Ok(None);
        };
        let Some(c) = tail.chars().next() else {
            return Ok(None);
        };
        let one = pos + c.len_utf8();
        if let Some(found) = self.markup_token(text, index, pos, c, can_open, depth)? {
            return Ok(Some(found));
        }
        if matches!(c, '^' | '_')
            && script_allowed
            && previous.is_some_and(|p| !p.is_whitespace() && p != '(')
            && let Some((end, body)) = index.script(text, pos, self.setting("^", "t"))
        {
            let body = self.inlines(body, depth + 1)?;
            return Ok(token(
                end,
                if c == '_' {
                    Inline::Subscript(body)
                } else {
                    Inline::Superscript(body)
                },
            ));
        }
        if tail.starts_with("[[")
            && let Some((end, url, description)) = index.link(text, pos + 2)
        {
            return Ok(token(end, self.link(url, description, depth)?));
        }
        if tail.starts_with("<<")
            && !tail.starts_with("<<<")
            && previous != Some('<')
            && let Some(close) = index.find(pos + 2, ">>")
        {
            let target = weavon_core::shared::str_range(text, pos + 2, close);
            if valid_target(target) {
                return Ok(token(
                    text.len()
                        - weavon_core::shared::str_from(text, close + 2)
                            .trim_start_matches([' ', '\t'])
                            .len(),
                    Inline::span(Attr::new(target, vec![], vec![]), vec![]),
                ));
            }
        }
        if tail.starts_with("[fn:")
            && let Some(close) = index.group(pos)
        {
            let inside = weavon_core::shared::str_range(text, pos + 4, close);
            return self.footnote(inside, tail, pos, close, depth);
        }
        if c == '['
            && self.enabled(Extension::Citations)
            && let Some(close) = index.citation(pos)
            && let Some(cite) = self.citation(text.at(pos..=close), depth)?
        {
            return Ok(token(close + 1, cite));
        }
        if tail.starts_with("{{{")
            && let Some(end) = index.macro_end(pos)
        {
            let expression = weavon_core::shared::str_range(text, pos + 3, end);
            if let Some(result) = self.expand(expression, depth)? {
                return Ok(token(end + 3, Inline::span(Attr::default(), result)));
            }
            return Ok(token(
                end + 3,
                Inline::Str(weavon_core::shared::text_from(
                    weavon_core::shared::str_range(text, pos, end + 3),
                )),
            ));
        }
        if c == '<'
            && let Some(end) = index.find(one, ">")
        {
            let url = weavon_core::shared::str_range(text, one, end);
            if standard_uri(url) && !url.chars().any(|c| c.is_whitespace() || c == '<') {
                return Ok(token(
                    end + 1,
                    Inline::link(
                        Attr::default(),
                        vec![Inline::Str(weavon_core::shared::text_from(url))],
                        Target::new(url, ""),
                    ),
                ));
            }
        }
        if let Some(found) = self.word_token(text, index, pos, tail, c, previous) {
            return Ok(Some(found));
        }
        self.quote_token(text, index, pos, c, can_open, depth)
    }

    fn markup_token(
        &mut self,
        text: &str,
        index: &Index,
        pos: usize,
        c: char,
        can_open: bool,
        depth: usize,
    ) -> Result<Token> {
        let one = pos + c.len_utf8();
        if let Some(close) = index.code_end(c, pos, can_open) {
            let attr = if c == '=' {
                Attr::new("", vec![weavon_core::shared::text_from("verbatim")], vec![])
            } else {
                Attr::default()
            };
            return Ok(token(
                close + 1,
                Inline::code(
                    attr,
                    weavon_ast::Text::from(
                        weavon_core::shared::str_range(text, one, close).replace('\n', " "),
                    ),
                ),
            ));
        }
        if "*/_+".contains(c)
            && can_open
            && self.setting("*", "t") != "nil"
            && let Some(close) = index.markup(pos)
        {
            let body = self.inlines(weavon_core::shared::str_range(text, one, close), depth + 1)?;
            let item = match c {
                '*' => Inline::Strong(body),
                '/' => Inline::Emph(body),
                '_' => Inline::Underline(body),
                _ => Inline::Strikeout(body),
            };
            return Ok(token(close + 1, item));
        }
        Ok(None)
    }

    fn word_token(
        &self,
        text: &str,
        index: &Index,
        pos: usize,
        tail: &str,
        c: char,
        previous: Option<char>,
    ) -> Token {
        let special = self.setting(
            "-",
            if self.enabled(Extension::SpecialStrings) || self.enabled(Extension::Smart) {
                "t"
            } else {
                "nil"
            },
        ) == "t";
        if previous.is_none_or(|p| !p.is_alphanumeric())
            && tail.starts_with("src_")
            && let Some((end, item)) = inline_source(text, index, pos)
        {
            return Some((pos + end, item));
        }
        if previous.is_none_or(|p| !p.is_alphanumeric())
            && tail.starts_with("cite")
            && self.enabled(Extension::Citations)
            && let Some((end, cite)) = org_ref_citation(tail)
        {
            return token(pos + end, cite);
        }
        if previous.is_none_or(|p| !p.is_alphanumeric() && p != '`')
            && let Some(url) = bare_uri(tail)
        {
            return token(
                pos + url.len(),
                Inline::link(
                    Attr::default(),
                    vec![Inline::Str(weavon_core::shared::text_from(url))],
                    Target::new(url.replace('[', "%5B").replace(']', "%5D"), ""),
                ),
            );
        }
        if let Some((end, format, raw)) = raw_inline(text, index, pos) {
            return token(
                end,
                Inline::raw_inline(Format::new(format), weavon_core::shared::text_from(raw)),
            );
        }
        if c == '$'
            && let Some((end, content, kind)) = index.math(text, pos)
        {
            return token(
                end,
                Inline::Math(kind, weavon_core::shared::text_from(content)),
            );
        }
        if c == '\\'
            && let Some(result) = self.backslash(text, index, pos)
        {
            return Some(result);
        }
        if special {
            for (source, result) in [("---", "—"), ("--", "–"), ("...", "…"), ("\\-", "\u{ad}")]
            {
                if tail.starts_with(source) {
                    return token(
                        pos + source.len(),
                        Inline::Str(weavon_core::shared::text_from(result)),
                    );
                }
            }
        }
        None
    }

    fn quote_token(
        &mut self,
        text: &str,
        index: &Index,
        pos: usize,
        c: char,
        can_open: bool,
        depth: usize,
    ) -> Result<Token> {
        let one = pos + c.len_utf8();
        let smart = self.setting(
            "'",
            if self.enabled(Extension::Smart) || self.enabled(Extension::SmartQuotes) {
                "t"
            } else {
                "nil"
            },
        ) == "t";
        if smart && matches!(c, '\'' | '"') {
            if can_open && let Some(close) = index.quote(pos) {
                let content =
                    self.inlines(weavon_core::shared::str_range(text, one, close), depth + 1)?;
                let kind = if c == '\'' {
                    QuoteType::SingleQuote
                } else {
                    QuoteType::DoubleQuote
                };
                return Ok(token(close + 1, Inline::Quoted(kind, content)));
            }
            if c == '\'' {
                return Ok(token(one, Inline::Str(weavon_core::shared::text_from("’"))));
            }
        }
        Ok(None)
    }

    pub(super) fn collect_inline_definitions(&mut self, text: &str, depth: usize) {
        if self.check_depth(depth).is_err() || (!text.contains("[fn:") && !text.contains("<<")) {
            return;
        }
        let following = text.chars().next_back().filter(|c| c.is_whitespace());
        let text = text.trim();
        let index = Index::new(text, following);
        let mut position = 0;
        let mut seen_pre = false;
        while let Some(c) = next(text, position) {
            let tail = weavon_core::shared::str_from(text, position);
            let previous = weavon_core::shared::str_to(text, position)
                .chars()
                .next_back();
            let can_open = previous.is_none_or(pre_char) || !seen_pre;
            let end = if let Some(close) = index.code_end(c, position, can_open) {
                close + 1
            } else if "*/_+".contains(c)
                && can_open
                && self.setting("*", "t") != "nil"
                && let Some(close) = index.markup(position)
            {
                self.collect_inline_definitions(
                    weavon_core::shared::str_range(text, position + 1, close),
                    depth + 1,
                );
                close + 1
            } else if tail.starts_with("[[")
                && let Some((end, _, description)) = index.link(text, position + 2)
            {
                if let Some(description) = description {
                    self.collect_inline_definitions(description, depth + 1);
                }
                end
            } else if tail.starts_with("[fn:")
                && let Some(end) = index.group(position)
            {
                let body = weavon_core::shared::str_range(text, position + 4, end);
                let label_end = body.find(|c| !label_char(c)).unwrap_or(body.len());
                if label_end > 0
                    && let Some(content) =
                        body.get(label_end..).unwrap_or_default().strip_prefix(':')
                {
                    let key = body.get(..label_end).unwrap_or_default();
                    let val = Footnote::Inline(content.into());
                    if let Some((_, slot)) = self.notes.iter_mut().find(|(k, _)| k == key) {
                        *slot = val;
                    } else {
                        self.notes.push((key.into(), val));
                    }
                }
                end + 1
            } else if tail.starts_with("<<")
                && !tail.starts_with("<<<")
                && previous != Some('<')
                && let Some(close) = index.find(position + 2, ">>")
                && valid_target(weavon_core::shared::str_range(text, position + 2, close))
            {
                self.targets
                    .insert(weavon_core::shared::str_range(text, position + 2, close).into());
                close + 2
            } else if let Some((end, _, _)) = raw_inline(text, &index, position) {
                end
            } else if c == '$'
                && let Some((end, _, _)) = index.math(text, position)
            {
                end
            } else if c == '\\'
                && let Some((end, _, _)) = latex_math(text, &index, position)
            {
                end
            } else {
                position + c.len_utf8()
            };
            seen_pre |= weavon_core::shared::str_range(text, position, end)
                .chars()
                .any(pre_char);
            position = end;
        }
    }

    fn expand(&mut self, expression: &str, depth: usize) -> Result<Option<Vec<Inline>>> {
        let (name, args) = expression
            .split_once('(')
            .map_or((expression, ""), |(name, args)| {
                (name, args.strip_suffix(')').unwrap_or(args))
            });
        if self.active_macros.len() >= self.context.limits.max_nesting_depth.min(32)
            || self.active_macros.iter().any(|active| active == name)
        {
            return Ok(None);
        }
        let Some(body) = self.macros.get(name) else {
            return Ok(None);
        };
        let mut arguments = vec![String::new()];
        let mut chars = args.chars().peekable();
        let mut nested = 0usize;
        while let Some(c) = chars.next() {
            if c == ',' && nested == 0 {
                arguments.push(String::new());
            } else if let Some(argument) = arguments.last_mut() {
                if c == '(' {
                    nested += 1;
                }
                if c == ')' {
                    nested = nested.saturating_sub(1);
                }
                if c == '\\' && chars.next_if_eq(&',').is_some() {
                    argument.push(',');
                } else {
                    argument.push(c);
                }
            }
        }
        let mut expanded = String::new();
        let mut parts = body.split('$');
        if let Some(first) = parts.next() {
            expanded.push_str(first);
        }
        let limit = self.remaining();
        for part in parts {
            let digit = part
                .as_bytes()
                .first()
                .copied()
                .filter(|b| (b'1'..=b'9').contains(b));
            let (value, rest) = digit.map_or(("$", part), |digit| {
                (
                    arguments
                        .get(usize::from(digit - b'1'))
                        .map_or("", |arg| arg.trim()),
                    weavon_core::shared::str_from(part, 1),
                )
            });
            if (expanded
                .len()
                .saturating_add(value.len())
                .saturating_add(rest.len()) as u64)
                > limit
            {
                return Err(crate::BoxError::from(Error::Parse(
                    weavon_core::shared::text_from("Org macro expansion exceeds the size limit."),
                )));
            }
            expanded.push_str(value);
            expanded.push_str(rest);
        }
        self.charge(expanded.len() as u64)?;
        if let Some(call) = expanded
            .trim()
            .strip_prefix("{{{")
            .and_then(|tail| tail.strip_suffix("}}}"))
        {
            let nested = call.split('(').next().unwrap_or(call);
            if self.active_macros.iter().any(|active| active == nested) {
                return Ok(None);
            }
        }
        self.active_macros.push(name.into());
        let result = self.inlines(&expanded, depth + 1);
        self.active_macros.pop();
        result.map(Some)
    }
}

enum TokenItem {
    Inline(Inline),
    Skip,
    Latex(Vec<Inline>, &'static str),
}

type Token = Option<(usize, TokenItem)>;

fn token(end: usize, inline: Inline) -> Token {
    Some((end, TokenItem::Inline(inline)))
}

fn raw_inline<'a>(text: &'a str, index: &Index, pos: usize) -> Option<(usize, &'a str, &'a str)> {
    if !weavon_core::shared::str_from(text, pos).starts_with("@@") {
        return None;
    }
    let end = index.find(pos + 2, "@@")?;
    let (format, raw) = weavon_core::shared::str_range(text, pos + 2, end).split_once(':')?;
    (!format.is_empty()
        && format
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    .then_some((end + 2, format, raw))
}

/// Reads an inline source block `src_LANG[HEADERS]{BODY}`. A block that
/// exports no code gives nothing.
fn inline_source(text: &str, index: &Index, pos: usize) -> Option<(usize, TokenItem)> {
    let start = pos + "src_".len();
    let lang_end = index.word_end(text, start);
    let lang = weavon_core::shared::str_range(text, start, lang_end);
    if lang.is_empty() {
        return None;
    }
    let mut headers = "";
    let mut open = lang_end;
    if weavon_core::shared::str_from(text, open).starts_with('[') {
        let close = index.next_match(open + 1, "]")?;
        headers = weavon_core::shared::str_range(text, open + 1, close).trim();
        if !headers.is_empty() && !headers.starts_with(':') {
            return None;
        }
        open = close + 1;
    }
    if !weavon_core::shared::str_from(text, open).starts_with('{') {
        return None;
    }
    let close = index.next_match(open + 1, "}")?;
    let end = close + 1 - pos;
    let body = weavon_core::shared::str_range(text, open + 1, close);
    let mut attr = Attr::default();
    super::blocks::language(lang, &mut attr);
    attr.attributes
        .extend(super::directives::attributes(headers));
    if matches!(attr.get("exports"), Some("none" | "results")) {
        return Some((end, TokenItem::Skip));
    }
    Some((
        end,
        TokenItem::Inline(Inline::code(attr, weavon_core::shared::text_from(body))),
    ))
}

fn next(text: &str, pos: usize) -> Option<char> {
    text.get(pos..)?.chars().next()
}

fn flush(plain: &mut Text, output: &mut Vec<Inline>) {
    if !plain.is_empty() {
        output.push(Inline::Str(std::mem::take(plain)));
    }
}

fn east_asian(c: char) -> bool {
    matches!(c as u32, 0x2e80..=0x9fff | 0xac00..=0xd7ff | 0xf900..=0xfaff | 0xff01..=0xff60 | 0x20000..=0x323af)
}

fn label_char(c: char) -> bool {
    c.is_alphanumeric() || "-_".contains(c)
}

fn valid_label(label: &str) -> bool {
    label.chars().all(label_char)
}
