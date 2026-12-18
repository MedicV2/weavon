use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Citation, CitationMode, Format, Inline, MathType, QuoteType, Target};
use weavon_core::{Extension, SourcePos};

use super::directives::field;
use super::{Parser, Reference, attr, key, str_inline};

#[cfg(test)]
thread_local! {
    static CLOSER_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static NAME_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

const DELIMITERS: [&str; 7] = ["**", "*", "``", "`", "|", "'", "\""];

fn before(c: Option<char>) -> bool {
    c.is_none_or(|c| c.is_whitespace() || "-:/'\"<([{\u{2018}\u{201c}\u{2019}\u{201d}".contains(c))
}

fn after(c: Option<char>) -> bool {
    c.is_none_or(|c| c.is_whitespace() || "-:/'\">)]}.,;!?_\\\u{2019}\u{201d}\u{2014}".contains(c))
}

fn paired(open: Option<char>, close: Option<char>) -> bool {
    matches!(
        (open, close),
        (Some('('), Some(')'))
            | (Some('['), Some(']'))
            | (Some('{'), Some('}'))
            | (Some('<'), Some('>'))
            | (Some('"'), Some('"'))
            | (Some('\''), Some('\''))
    )
}

fn first(text: &str) -> Option<char> {
    text.chars().next()
}

fn opening(text: &str, marker: &str) -> bool {
    text.strip_prefix(marker).and_then(first).is_some_and(|c| {
        !c.is_whitespace() && (matches!(marker, "``" | "**") || Some(c) != first(marker))
    })
}

fn flush(word: &mut String, out: &mut Vec<Inline>) {
    if !word.is_empty() {
        out.push(str_inline(std::mem::take(word)));
    }
}

fn role_prefix(text: &str) -> Option<(&str, usize)> {
    let end = 1 + text
        .strip_prefix(':')?
        .bytes()
        .take_while(|c| c.is_ascii_alphanumeric() || b":-_+.".contains(c))
        .count();
    let name = text.get(1..end)?.trim_end_matches(':');
    (end > 1
        && !name.is_empty()
        && text.get(end..)?.starts_with('`')
        && text.as_bytes().get(end - 1) == Some(&b':'))
    .then_some((name, end))
}

fn suffix_role(text: &str) -> Option<&str> {
    let tail = text.strip_prefix(':')?;
    let end = tail
        .bytes()
        .take_while(|c| c.is_ascii_alphanumeric() || b":-_+.".contains(c))
        .count();
    let separator = weavon_core::shared::str_to(tail, end).rfind(':')?;
    let name = weavon_core::shared::str_to(tail, separator);
    (!name.is_empty()
        && (after(first(weavon_core::shared::str_from(tail, separator + 1)))
            || weavon_core::shared::str_from(tail, separator + 1).starts_with('`')))
    .then_some(name)
}

fn closing(text: &str, start: usize, marker: &str) -> Option<usize> {
    let mut prev = text.get(..start)?.chars().next_back();
    let mut escaped = false;
    for (offset, c) in text.get(start..)?.char_indices() {
        #[cfg(test)]
        CLOSER_STEPS.with(|steps| steps.set(steps.get() + 1));
        let i = start + offset;
        let after_text = prev.is_some_and(|c| !c.is_whitespace());
        let tail = weavon_core::shared::str_from(text, i).strip_prefix(marker);
        // Pandoc ends emphasis at the first marker, also after white space.
        if !escaped
            && tail.is_some_and(|tail| {
                weavon_ast::match_name! { marker,
                    "*" | "**" => true,
                    "`" => first(tail).is_none_or(|c| !c.is_alphanumeric()),
                    "|" => after_text,
                    _ => after_text && after(first(tail)),
                }
            })
        {
            return Some(i);
        }
        escaped = c == '\\' && !escaped;
        prev = Some(c);
    }
    None
}

pub(super) fn words(text: &str, east_asian: bool) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(escaped) = chars.next() {
                if !escaped.is_whitespace() {
                    word.push(escaped);
                }
            } else {
                word.push(c);
            }
        } else if c.is_whitespace() {
            let wide_before = word.chars().next_back().is_some_and(wide);
            flush(&mut word, &mut out);
            let mut newline = c == '\n';
            while chars.peek().is_some_and(|c| c.is_whitespace()) {
                newline |= chars.next() == Some('\n');
            }
            if !newline || !east_asian || !wide_before || !chars.peek().copied().is_some_and(wide) {
                out.push(if newline {
                    Inline::SoftBreak
                } else {
                    Inline::Space
                });
            }
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

fn emphasis_words(text: &str, east_asian: bool) -> Vec<Inline> {
    let mut out = words(text, east_asian);
    while matches!(out.last(), Some(Inline::Space | Inline::SoftBreak)) {
        out.pop();
    }
    out
}

/// As in the inline builder of Pandoc, an inline joins its content to an
/// inline of the same kind just before it.
fn push_joined(out: &mut Vec<Inline>, inline: Inline) {
    let inline = match (out.last_mut(), inline) {
        (Some(Inline::Emph(last)), Inline::Emph(more))
        | (Some(Inline::Strong(last)), Inline::Strong(more))
        | (Some(Inline::Subscript(last)), Inline::Subscript(more))
        | (Some(Inline::Superscript(last)), Inline::Superscript(more)) => {
            return last.extend(more);
        }
        (_, inline) => inline,
    };
    out.push(inline);
}

fn wide(c: char) -> bool {
    weavon_layout::real_length(c.encode_utf8(&mut [0; 4])) == 2
}

fn uri_end(text: &str) -> Option<usize> {
    let scheme = text
        .bytes()
        .take(16)
        .take_while(u8::is_ascii_alphabetic)
        .count();
    if !weavon_ast::is_name!(
        text.get(..scheme)?,
        "http" | "https" | "ftp" | "ftps" | "mailto" | "tel" | "news" | "irc" | "file"
    ) || text.as_bytes().get(scheme) != Some(&b':')
    {
        return None;
    }
    let mut end = 0;
    let mut balance = 0usize;
    for (i, c) in text.char_indices() {
        match c {
            '(' => balance += 1,
            ')' if balance == 0 => break,
            ')' => balance -= 1,
            _ if c.is_whitespace() || "<>`”\"".contains(c) => break,
            _ => {}
        }
        end = i + c.len_utf8();
    }
    end = text
        .get(..end)?
        .trim_end_matches(['.', ',', ';', ':', '!', '?'])
        .len();
    (end > scheme + 1).then_some(end)
}

fn email_end(text: &str) -> (Option<usize>, usize) {
    let local = text
        .bytes()
        .take_while(|c| c.is_ascii_alphanumeric() || b"._+-%/".contains(c))
        .count();
    #[cfg(test)]
    CLOSER_STEPS.with(|steps| steps.set(steps.get() + local));
    let end = (|| {
        let domain = text.get(local..)?.strip_prefix('@')?;
        let len = domain
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || b".-".contains(c))
            .count();
        let domain = domain.get(..len)?.trim_end_matches('.');
        let (host, tld) = domain.split_once('.')?;
        (!host.is_empty()
            && tld
                .bytes()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphabetic()))
        .then_some(local + 1 + domain.len())
    })();
    (end, local)
}

fn autolink(label: &str, email: bool) -> Inline {
    let url = if email {
        weavon_ast::join_text!("mailto:", label)
    } else {
        label.to_owned()
    };
    Inline::link(
        Attr::default(),
        vec![str_inline(label)],
        Target::new(url, ""),
    )
}

fn name_char(c: char) -> bool {
    #[cfg(test)]
    NAME_STEPS.with(|steps| steps.set(steps.get() + 1));
    c.is_alphanumeric() || "-.:+_".contains(c)
}

fn internal_name(text: &str) -> Option<&str> {
    if !first(text).is_some_and(char::is_alphanumeric) {
        return None;
    }
    let mut end = 0;
    let mut separator = false;
    for (i, c) in text.char_indices() {
        if !name_char(c) {
            break;
        }
        if c.is_alphanumeric() {
            end = i + c.len_utf8();
            separator = false;
        } else if separator {
            break;
        } else {
            separator = true;
        }
    }
    Some(weavon_core::shared::str_to(text, end))
}

fn inline_whitespace(c: char) -> bool {
    c.is_whitespace() && c != '\u{a0}'
}

fn trim_inline_end(text: &str) -> &str {
    text.trim_end_matches(inline_whitespace)
}

const MISSING: usize = usize::MAX;

struct ScanState<'a> {
    text: &'a str,
    end: usize,
    depth: usize,
    smart: bool,
    ealb: bool,
    closers: [usize; DELIMITERS.len()],
    out: Vec<Inline>,
    word: String,
    cursor: usize,
    prev: Option<char>,
    markup_can_start: bool,
    role_end: usize,
    email_end_offset: usize,
    name_start: usize,
    non_name_end: usize,
    invalid_name_end: usize,
}

impl ScanState<'_> {
    #[inline(always)]
    fn whitespace(&mut self, rest: &str) {
        flush(&mut self.word, &mut self.out);
        let len = rest.len()
            - rest
                .trim_start_matches(|c: char| c.is_whitespace() && c != '\u{a0}')
                .len();
        let newline = weavon_core::shared::str_to(rest, len).contains('\n');
        if !newline
            || !self.ealb
            || !self.prev.is_some_and(wide)
            || !first(weavon_core::shared::str_from(rest, len)).is_some_and(wide)
        {
            self.out.push(if newline {
                Inline::SoftBreak
            } else {
                Inline::Space
            });
        }
        self.cursor += len;
        self.markup_can_start = true;
    }

    #[inline(always)]
    fn standalone_uri(&mut self, rest: &str) -> Option<(usize, Inline)> {
        if let Some(end) = uri_end(rest) {
            return Some((end, autolink(weavon_core::shared::str_to(rest, end), false)));
        }
        if self.cursor >= self.email_end_offset {
            let (end, local) = email_end(rest);
            self.email_end_offset = self.cursor + local;
            if let Some(end) = end {
                return Some((end, autolink(weavon_core::shared::str_to(rest, end), true)));
            }
        }
        None
    }

    #[inline(always)]
    fn push_parsed(&mut self, parsed: Option<(usize, Inline)>, c: char, rest: &str, next: usize) {
        if let Some((len, inline)) = parsed {
            flush(&mut self.word, &mut self.out);
            push_joined(&mut self.out, inline);
            self.cursor += len;
            self.markup_can_start = true;
            return;
        } else if self.smart && rest.starts_with("...") {
            self.word.push('\u{2026}');
            self.cursor += 3;
        } else if self.smart && rest.starts_with("--") {
            let em = rest.starts_with("---");
            self.word.push(if em { '\u{2014}' } else { '\u{2013}' });
            self.cursor += if em { 3 } else { 2 };
        } else {
            self.word.push(if self.smart && c == '\'' {
                '\u{2019}'
            } else {
                c
            });
            self.cursor = next;
        }
        self.markup_can_start = false;
    }

    #[inline(always)]
    fn update_name_bounds(&mut self) {
        if self.word.is_empty() {
            self.name_start = 0;
            self.non_name_end = 0;
            self.invalid_name_end = 0;
            return;
        }
        if self
            .word
            .chars()
            .rev()
            .take(2)
            .filter(|&c| !c.is_alphanumeric() && name_char(c))
            .count()
            == 2
        {
            self.invalid_name_end = self.word.len();
        }
        if self
            .word
            .chars()
            .next_back()
            .is_some_and(|last| !name_char(last))
        {
            self.non_name_end = self.word.len();
        }
        if before(self.prev) && !matches!(self.prev, Some('-' | ':')) {
            self.name_start = self.word.len();
        }
    }
}

impl Parser<'_> {
    pub(super) fn inlines(&mut self, text: &str, pos: &SourcePos) -> Vec<Inline> {
        self.untrimmed_inlines(text.trim_matches(inline_whitespace), pos)
    }

    pub(super) fn untrimmed_inlines(&mut self, text: &str, pos: &SourcePos) -> Vec<Inline> {
        self.scan(text, pos, 0, text.len(), &mut |_| text.len())
    }

    /// Reads a paragraph. A double-backtick literal can extend past the end
    /// of the paragraph. Resume at the end of the paragraph that contains it.
    pub(super) fn paragraph(
        &mut self,
        text: &str,
        end: usize,
        pos: &SourcePos,
        mut paragraph_end: impl FnMut(usize) -> usize,
    ) -> Vec<Inline> {
        let trimmed = weavon_core::shared::str_to(text, end).trim_start_matches(inline_whitespace);
        let start = end - trimmed.len();
        self.scan(
            weavon_core::shared::str_from(text, start),
            pos,
            0,
            trim_inline_end(trimmed).len(),
            &mut |close| paragraph_end(start + close) - start,
        )
    }

    fn scan(
        &mut self,
        text: &str,
        pos: &SourcePos,
        depth: usize,
        end: usize,
        paragraph_end: &mut dyn FnMut(usize) -> usize,
    ) -> Vec<Inline> {
        let mut s = ScanState {
            text,
            end,
            depth,
            smart: self.enabled(Extension::Smart),
            ealb: self.enabled(Extension::EastAsianLineBreaks),
            closers: [0; DELIMITERS.len()],
            out: Vec::new(),
            word: String::new(),
            cursor: 0,
            prev: None,
            markup_can_start: true,
            role_end: 0,
            email_end_offset: 0,
            name_start: 0,
            non_name_end: 0,
            invalid_name_end: 0,
        };
        while let Some(c) = first(weavon_core::shared::str_range(text, s.cursor, s.end)) {
            let rest = weavon_core::shared::str_range(text, s.cursor, s.end);
            let next = s.cursor + c.len_utf8();
            if c.is_whitespace() && c != '\u{a0}' {
                s.whitespace(rest);
            } else if c == '\\' {
                if let Some(escaped) = first(weavon_core::shared::str_range(text, next, s.end)) {
                    s.cursor = next + escaped.len_utf8();
                    if escaped.is_whitespace() {
                        if first(weavon_core::shared::str_range(text, s.cursor, s.end))
                            .is_some_and(|c| "*:`|[_".contains(c))
                        {
                            flush(&mut s.word, &mut s.out);
                            s.name_start = 0;
                            s.non_name_end = 0;
                        }
                        s.markup_can_start = true;
                        s.prev = Some(' ');
                        continue;
                    }
                    s.word.push(escaped);
                } else {
                    s.word.push(c);
                    s.cursor = next;
                }
                s.markup_can_start = false;
            } else {
                let mut parsed = None;
                if (s.markup_can_start || before(s.prev)) && c.is_ascii_alphanumeric() {
                    parsed = s.standalone_uri(rest);
                }
                if parsed.is_none()
                    && (before(s.prev)
                        || s.markup_can_start
                        || matches!(c, ':' | '|')
                        || rest.starts_with("``")
                        || c == '`' && s.prev == Some('`') && s.word.is_empty())
                {
                    parsed = self.markup(&mut s, c, rest, pos, paragraph_end);
                }
                if parsed.is_none() && c == '_' {
                    parsed = self.simple_reference(&mut s, rest, pos);
                }
                s.push_parsed(parsed, c, rest, next);
            }
            s.prev = weavon_core::shared::str_to(text, s.cursor)
                .chars()
                .next_back();
            s.update_name_bounds();
        }
        flush(&mut s.word, &mut s.out);
        s.out
    }

    #[inline(always)]
    fn markup(
        &mut self,
        s: &mut ScanState<'_>,
        c: char,
        rest: &str,
        pos: &SourcePos,
        paragraph_end: &mut dyn FnMut(usize) -> usize,
    ) -> Option<(usize, Inline)> {
        let text = s.text;
        let cursor = s.cursor;
        let mut parsed = None;
        let role = if c == ':' && cursor >= s.role_end {
            let run = rest
                .bytes()
                .take_while(|c| c.is_ascii_alphanumeric() || b":-_+.".contains(c))
                .count();
            s.role_end = cursor + run;
            role_prefix(rest)
        } else {
            None
        };
        let internal = rest.starts_with("_`");
        let offset = role.map_or(usize::from(internal), |(_, len)| len);
        let tail = weavon_core::shared::str_from(rest, offset);
        if c == '_'
            && !internal
            && let Some(name) = internal_name(weavon_core::shared::str_from(rest, 1))
        {
            parsed = Some((1 + name.len(), self.internal_target(name)));
        }
        if c == '[' {
            let len = weavon_core::shared::str_from(rest, 1)
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || b"#*-_.:".contains(b))
                .count();
            if len > 0
                && rest.get(1 + len..).is_some_and(|s| {
                    s.starts_with("]_") && after(first(weavon_core::shared::str_from(s, 2)))
                })
            {
                parsed = Some((
                    len + 3,
                    self.reference(
                        Reference::Note(weavon_core::shared::str_range(rest, 1, 1 + len).into()),
                        pos,
                    ),
                ));
            }
        }
        if parsed.is_none() {
            for (kind, marker) in DELIMITERS.iter().enumerate() {
                if kind >= 5 && (!s.smart || s.depth >= 16) {
                    continue;
                }
                let Some(content) = tail.strip_prefix(marker) else {
                    continue;
                };
                if !matches!(kind, 2 | 3) && !opening(tail, marker) {
                    continue;
                }
                if matches!(kind, 0..=4) && paired(s.prev, first(content)) {
                    continue;
                }
                let start = cursor + offset + marker.len();
                if s.closers.copy_at(kind) <= start {
                    s.closers[kind] = if kind == 2 {
                        weavon_core::shared::str_from(text, start)
                            .find(marker)
                            .map(|offset| start + offset)
                    } else {
                        closing(weavon_core::shared::str_to(text, s.end), start, marker)
                    }
                    .unwrap_or(MISSING);
                }
                let close = s.closers[kind];
                if close == MISSING || close < start || close == start && kind != 2 {
                    continue;
                }
                let after_close = close + marker.len();
                if after_close > s.end {
                    s.end = trim_inline_end(weavon_core::shared::str_to(
                        text,
                        paragraph_end(after_close),
                    ))
                    .len();
                    s.closers.fill(0);
                }
                let value = weavon_core::shared::str_range(text, start, close);
                let mut size = after_close - cursor;
                let suffix = weavon_core::shared::str_range(text, after_close, s.end);
                if kind == 3
                    && role.is_none()
                    && !internal
                    && suffix.starts_with(':')
                    && suffix_role(suffix).is_none()
                {
                    continue;
                }
                let inline = match kind {
                    0 => Inline::Strong(emphasis_words(value, s.ealb)),
                    1 => Inline::Emph(emphasis_words(value, s.ealb)),
                    2 => Inline::code(
                        Attr::default(),
                        weavon_core::shared::text_owned(value.trim().replace('\n', " ")),
                    ),
                    3 if internal => self.internal_target(value),
                    3 if role.is_none() && suffix.starts_with('_') => {
                        let anonymous = suffix.starts_with("__");
                        size += if anonymous { 2 } else { 1 };
                        self.phrase_link(value, anonymous, pos)
                    }
                    3 => {
                        let trailing = if role.is_none() {
                            suffix_role(suffix)
                        } else {
                            None
                        };
                        size += trailing.map_or(0, |r| r.len() + 2);
                        let name = role
                            .map(|(r, _)| r)
                            .or(trailing)
                            .unwrap_or(&self.default_role);
                        self.role(name, value)
                    }
                    4 => {
                        let linked = suffix.starts_with('_');
                        size += usize::from(linked);
                        self.reference(Reference::Substitution(value.to_owned(), linked), pos)
                    }
                    _ => Inline::Quoted(
                        if kind == 5 {
                            QuoteType::SingleQuote
                        } else {
                            QuoteType::DoubleQuote
                        },
                        self.scan(value, pos, s.depth + 1, value.len(), &mut |_| value.len()),
                    ),
                };
                parsed = Some((size, inline));
                break;
            }
        }
        parsed
    }

    #[inline(always)]
    fn simple_reference(
        &mut self,
        s: &mut ScanState<'_>,
        rest: &str,
        pos: &SourcePos,
    ) -> Option<(usize, Inline)> {
        if s.non_name_end > s.name_start
            || s.invalid_name_end > s.name_start
            || !s
                .word
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        {
            return None;
        }
        let len = if rest.starts_with("__") { 2 } else { 1 };
        if !(after(first(weavon_core::shared::str_from(rest, len)))
            && first(weavon_core::shared::str_from(&s.word, s.name_start))
                .is_some_and(char::is_alphanumeric))
        {
            return None;
        }
        let name = s.word.split_from(s.name_start);
        let label = vec![str_inline(&name)];
        let reference = if len == 2 {
            Reference::Anonymous(label)
        } else {
            Reference::Link(key(&name), label)
        };
        Some((len, self.reference(reference, pos)))
    }

    fn internal_target(&mut self, value: &str) -> Inline {
        let label = words(value, self.enabled(Extension::EastAsianLineBreaks));
        let id = weavon_core::shared::auto_identifier(&label, self.options.extensions);
        self.targets.insert(
            key(value),
            super::TargetDef::Url(weavon_ast::join_text!("#", id)),
        );
        Inline::span(attr(id, &[]), label)
    }

    fn phrase_link(&mut self, value: &str, anonymous: bool, pos: &SourcePos) -> Inline {
        if let Some((label, url)) = value.strip_suffix('>').and_then(|s| s.rsplit_once('<')) {
            let url = url.trim();
            let name = label.trim();
            let label = words(if name.is_empty() { url } else { name }, false);
            if let Some(alias) = url
                .strip_suffix('_')
                .filter(|_| !url.contains(':') && !url.contains('/'))
            {
                if !anonymous && !name.is_empty() {
                    self.targets
                        .insert(key(name), super::TargetDef::Indirect(key(alias)));
                }
                return self.reference(Reference::Link(key(alias), label), pos);
            }
            let url: String = url.split_whitespace().collect();
            if !anonymous && !name.is_empty() {
                self.targets
                    .insert(key(name), super::TargetDef::Url(url.clone()));
            }
            return Inline::link(Attr::default(), label, Target::new(url, ""));
        }
        let label = words(value, false);
        let reference = if anonymous {
            Reference::Anonymous(label)
        } else {
            Reference::Link(key(value), label)
        };
        self.reference(reference, pos)
    }

    fn role(&self, role: &str, value: &str) -> Inline {
        let mut base = role;
        let mut format = None;
        let mut classes: Vec<weavon_ast::Text> = Vec::new();
        for _ in 0..self.context.limits.max_nesting_depth.min(128) {
            let Some((_, custom)) = self.roles.iter().find(|(k, _)| k == base) else {
                break;
            };
            for class in field(&custom.fields, "class")
                .unwrap_or(base)
                .split_whitespace()
                .chain(field(&custom.fields, "language"))
            {
                if !classes.iter().any(|c| c.as_str() == class) {
                    classes.push(weavon_core::shared::text_from(class));
                }
            }
            format = format.or_else(|| field(&custom.fields, "format"));
            base = &custom.base;
        }
        let text = || words(value, self.enabled(Extension::EastAsianLineBreaks));
        match base {
            "emphasis" => Inline::Emph(text()),
            "strong" => Inline::Strong(text()),
            "sub" | "subscript" => Inline::Subscript(text()),
            "sup" | "superscript" => Inline::Superscript(text()),
            "title" | "t" | "title-reference" | "title-ref" => {
                Inline::span(attr("", &["title-ref"]), text())
            }
            "literal" | "code" => Inline::code(
                Attr::new("", classes, Vec::new()),
                weavon_core::shared::text_from(value),
            ),
            "raw" => Inline::raw_inline(
                Format::new(format.unwrap_or_default()),
                weavon_core::shared::text_from(value),
            ),
            "math" => Inline::Math(MathType::InlineMath, weavon_core::shared::text_from(value)),
            "mark" => Inline::span(attr("", &["mark"]), text()),
            "RFC" | "PEP" | "rfc-reference" | "pep-reference" => {
                let rfc = matches!(base, "RFC" | "rfc-reference");
                let name = format!("{} {value}", if rfc { "RFC" } else { "PEP" });
                let url = if rfc {
                    format!("http://www.faqs.org/rfcs/rfc{value}.html")
                } else {
                    format!("http://www.python.org/dev/peps/pep-{value:0>4}/")
                };
                Inline::link(
                    Attr::default(),
                    vec![str_inline(&name)],
                    Target::new(url, name),
                )
            }
            role if role.starts_with("cite") => citation(role, value),
            "" => Inline::span(Attr::new("", classes, Vec::new()), text()),
            _ => Inline::code(
                Attr::new(
                    "",
                    vec![weavon_core::shared::text_from("interpreted-text")],
                    vec![(
                        weavon_core::shared::text_from("role"),
                        weavon_core::shared::text_from(role),
                    )],
                ),
                weavon_core::shared::text_from(value),
            ),
        }
    }
}

fn citation(role: &str, value: &str) -> Inline {
    let mode = weavon_ast::match_name! { role,
        "cite:t" | "cite:ct" => CitationMode::AuthorInText,
        "cite:year" | "cite:yearpar" => CitationMode::SuppressAuthor,
        _ => CitationMode::NormalCitation,
    };
    let citations = value
        .split(',')
        .enumerate()
        .map(|(index, text)| {
            let (prefix, text) = text
                .strip_prefix('{')
                .and_then(|text| text.split_once('}'))
                .unwrap_or(("", text));
            let (id, suffix) = text.split_once('{').unwrap_or((text, ""));
            Citation {
                id: weavon_core::shared::text_from(id),
                prefix: words(prefix, false),
                suffix: words(&suffix.replace('}', ""), false),
                mode: if index == 0 {
                    mode
                } else {
                    CitationMode::NormalCitation
                },
                note_num: 0,
                hash: 0,
            }
        })
        .collect();
    Inline::cite(citations, vec![str_inline(value)])
}

#[cfg(test)]
mod tests {
    use super::{CLOSER_STEPS, NAME_STEPS};
    use weavon_core::{Context, ReaderOptions, Sources};

    fn closer_steps(repeats: usize) -> usize {
        let input = format!(
            "{} {}",
            "*open **open `open ``open |open ".repeat(repeats),
            "a-".repeat(repeats)
        );
        CLOSER_STEPS.with(|steps| steps.set(0));
        let doc = super::super::read(
            &Sources::from_text(input),
            &ReaderOptions::default(),
            &mut Context::pure(),
        )
        .expect("document");
        assert_eq!(doc.blocks.len(), 1);
        CLOSER_STEPS.with(std::cell::Cell::get)
    }

    #[test]
    fn a_failed_closer_scan_needs_linear_steps() {
        let short = closer_steps(4_096);
        let long = closer_steps(16_384);
        assert!(short > 0 && long <= short * 5, "{short} -> {long}");
    }

    fn name_steps(input: String) -> usize {
        NAME_STEPS.with(|steps| steps.set(0));
        let doc = super::super::read(
            &Sources::from_text(input),
            &ReaderOptions::default(),
            &mut Context::pure(),
        )
        .expect("document");
        assert_eq!(doc.blocks.len(), 1);
        NAME_STEPS.with(std::cell::Cell::get)
    }

    #[test]
    fn rejected_internal_target_names_need_linear_steps() {
        for input in ["_-", "_a-_--"] {
            let short = name_steps(input.repeat(4_096));
            let long = name_steps(input.repeat(16_384));
            assert!(short > 0 && long <= short * 5, "{short} -> {long}");
        }
    }

    #[test]
    fn internal_target_names_with_a_failed_suffix_need_linear_steps() {
        let steps = |n| name_steps(format!("{}_-b", "_a-".repeat(n)));
        let short = steps(4_096);
        let long = steps(16_384);
        assert!(short > 0 && long <= short * 5, "{short} -> {long}");
    }

    #[test]
    fn rejected_link_reference_names_need_linear_steps() {
        let steps = |n| name_steps(format!("{}!{}", "a".repeat(n), "b_?".repeat(n / 3)));
        let short = steps(4_096);
        let long = steps(16_384);
        assert!(short > 0 && long <= short * 5, "{short} -> {long}");
    }

    #[test]
    fn trailing_backslash_in_paragraph_span_does_not_panic() {
        for input in [
            "``a`` \\",
            "``a`` \\  \n\nnext",
            "``a`` \\\n\n*em*",
            "hello \\  \n\nnext",
        ] {
            let doc = super::super::read(
                &Sources::from_text(input),
                &ReaderOptions::default(),
                &mut Context::pure(),
            )
            .expect("document");
            assert!(!doc.blocks.is_empty(), "{input:?}");
        }
    }
}
