use super::*;
use weavon_core::shared::{IntoText, text_from};

#[inline(always)]
pub(super) fn is_plain_other_payload(
    p: u32,
    tokens: &[Tok],
    pos: usize,
    is_bracket: bool,
    is_quote: bool,
    code_text: bool,
) -> bool {
    if (is_bracket && p == u32::from(b']')) || (is_quote && p == u32::from(b'\'')) {
        return false;
    }
    if !code_text {
        if p == u32::from(b'\'') || p == u32::from(b'`') {
            return false;
        }
        if p == u32::from(b'-')
            && tokens
                .get(pos + 1)
                .is_some_and(|t| t.tag() == KindTag::Other && t.raw_payload() == u32::from(b'-'))
        {
            return false;
        }
    }
    true
}

#[inline]
pub(super) fn coalesce_plain_text(
    tokens: &[Tok],
    mut pos: usize,
    mut end_byte: usize,
    is_bracket: bool,
    is_quote: bool,
    code_text: bool,
) -> (usize, usize) {
    while let Some(&next) = tokens.get(pos) {
        if !next.span.is_source() || next.span.byte_start() != end_byte {
            break;
        }
        match next.tag() {
            KindTag::Letters => {
                end_byte += next.span.len();
                pos += 1;
            }
            KindTag::Other
                if is_plain_other_payload(
                    next.raw_payload(),
                    tokens,
                    pos,
                    is_bracket,
                    is_quote,
                    code_text,
                ) =>
            {
                end_byte += next.span.len();
                pos += 1;
            }
            _ => break,
        }
    }
    (pos, end_byte)
}

pub(super) fn try_fast_inline_cmd(
    w: &[u8],
    tokens: &[Tok],
    input: &str,
    arg_start: usize,
    code_text: bool,
    can_fast_label: bool,
    out: &mut Inlines,
) -> Option<(usize, usize, LastInline)> {
    match w {
        b"emph" | b"textit" | b"textsl" | b"textbf" => {
            let (close_pos, inner_extra, mut inner) =
                scan_plain_group_inlines(tokens, input, arg_start, code_text)?;
            let wrap: fn(Vec<Inline>) -> Inline = if w == b"textbf" {
                Inline::Strong
            } else {
                Inline::Emph
            };
            let is_space = |inline: &Inline| matches!(inline, Inline::Space | Inline::SoftBreak);
            if !inner.0.first().is_some_and(is_space) && !inner.0.last().is_some_and(is_space) {
                out.push(wrap(inner.0));
                return Some((close_pos + 1, inner_extra, LastInline::Other));
            }
            push_extracting_spaces_from(out, &mut inner, wrap);
            Some((close_pos + 1, inner_extra, LastInline::of(out)))
        }
        b"texttt" => {
            let (close_pos, inner_extra, text_slice) =
                scan_plain_code_group(tokens, input, arg_start)?;
            let last_inline = if !text_slice.is_empty() {
                out.0
                    .push(Inline::code(Attr::default(), text_from(text_slice)));
                LastInline::Other
            } else {
                LastInline::of(out)
            };
            Some((close_pos + 1, inner_extra, last_inline))
        }
        b"url" => {
            let (close_pos, inner_extra, url_slice) = scan_plain_url_arg(tokens, input, arg_start)?;
            let url = text_from(url_slice);
            out.0.push(Inline::link(
                Attr::new("", vec!["uri".into_text()], vec![]),
                vec![Inline::Str(url.clone())],
                weavon_ast::Target::new(url, ""),
            ));
            Some((close_pos + 1, inner_extra, LastInline::Other))
        }
        b"href" => {
            let (url_close, url_extra, url_slice) = scan_plain_url_arg(tokens, input, arg_start)?;
            if !tokens
                .get(url_close + 1)
                .is_some_and(|t| t.tag() == KindTag::Open && t.span.len() == 1)
            {
                return None;
            }
            let (text_close, text_extra, text_inlines) =
                scan_plain_group_inlines(tokens, input, url_close + 2, code_text)?;
            out.0.push(Inline::link(
                Attr::default(),
                text_inlines.0,
                weavon_ast::Target::new(text_from(url_slice), ""),
            ));
            Some((text_close + 1, url_extra + text_extra, LastInline::Other))
        }
        b"label" if can_fast_label => {
            let (close_pos, inner_extra, label_slice) =
                scan_plain_arg_text(tokens, input, arg_start)?;
            let label = text_from(label_slice);
            out.0.push(Inline::span(
                Attr::new(label.clone(), vec![], vec![("label".into_text(), label)]),
                vec![],
            ));
            Some((close_pos + 1, inner_extra, LastInline::Other))
        }
        _ => None,
    }
}

#[inline]
fn scan_plain_group_inlines(
    tokens: &[Tok],
    input: &str,
    start_pos: usize,
    code_text: bool,
) -> Option<(usize, usize, Inlines)> {
    // Common case: single TextRun inside `{...}`, e.g. `\emph{lower tank}` or `\href{...}{operating limits}`.
    if let Some(&first) = tokens.get(start_pos)
        && first.tag() == KindTag::TextRun
        && first.span.is_source()
        && tokens
            .get(start_pos + 1)
            .is_some_and(|close| close.tag() == KindTag::Close && close.span.len() == 1)
    {
        let start_byte = first.span.byte_start();
        let run = input.at(start_byte..start_byte + first.span.len());
        let words = first.raw_payload() as usize;
        let mut vec = Vec::with_capacity(words * 2 - 1);
        let run_bytes = run.as_bytes();
        let mut w_start = 0usize;
        for (idx, &b) in run_bytes.iter().enumerate() {
            if b == b' ' {
                if !vec.is_empty() {
                    vec.push(Inline::Space);
                }
                vec.push(Inline::Str(text_from(run.at(w_start..idx))));
                w_start = idx + 1;
            }
        }
        if !vec.is_empty() {
            vec.push(Inline::Space);
        }
        vec.push(Inline::Str(text_from(run.at(w_start..))));
        return Some((start_pos + 1, words * 2 - 2, Inlines(vec)));
    }
    let mut pos = start_pos;
    let mut extra_bumps = 0usize;
    let mut inner = Inlines(Vec::with_capacity(4));
    let mut last_inline = LastInline::Empty;
    while let Some(&tok) = tokens.get(pos) {
        match tok.tag() {
            KindTag::Close if tok.span.len() == 1 => {
                return Some((pos, extra_bumps, inner));
            }
            KindTag::Space => {
                pos += 1;
                if last_inline != LastInline::Space && last_inline != LastInline::SoftBreak {
                    inner.0.push(Inline::Space);
                    last_inline = LastInline::Space;
                }
            }
            KindTag::Newline => {
                pos += 1;
                if last_inline == LastInline::Space {
                    if let Some(last) = inner.0.last_mut() {
                        *last = Inline::SoftBreak;
                    }
                    last_inline = LastInline::SoftBreak;
                } else if last_inline != LastInline::SoftBreak {
                    inner.0.push(Inline::SoftBreak);
                    last_inline = LastInline::SoftBreak;
                }
            }
            KindTag::Comment => {
                pos += 1;
            }
            KindTag::Tilde => {
                pos += 1;
                if last_inline == LastInline::NonEmptyStr {
                    if let Some(Inline::Str(last)) = inner.0.last_mut() {
                        last.push_str(NBSP);
                    }
                } else {
                    inner.0.push(Inline::Str(Text::new(NBSP)));
                    last_inline = LastInline::NonEmptyStr;
                }
            }
            KindTag::TextRun if tok.span.is_source() => {
                let start_byte = tok.span.byte_start();
                let end_byte = start_byte + tok.span.len();
                let run = input.at(start_byte..end_byte);
                let words = tok.raw_payload() as usize;
                extra_bumps += words * 2 - 2;
                inner.0.reserve(words * 2);
                let mut iter = run.split(' ');
                if let Some(first) = iter.next() {
                    if last_inline == LastInline::NonEmptyStr {
                        if let Some(Inline::Str(last)) = inner.0.last_mut() {
                            last.push_str(first);
                        }
                    } else {
                        inner.0.push(Inline::Str(text_from(first)));
                    }
                    for word in iter {
                        inner.0.push(Inline::Space);
                        inner.0.push(Inline::Str(text_from(word)));
                    }
                    last_inline = LastInline::NonEmptyStr;
                }
                pos += 1;
            }
            KindTag::Letters if tok.span.is_source() => {
                let start_byte = tok.span.byte_start();
                let (next_pos, end_byte) = coalesce_plain_text(
                    tokens,
                    pos + 1,
                    start_byte + tok.span.len(),
                    false,
                    false,
                    code_text,
                );
                pos = next_pos;
                let slice = input.at(start_byte..end_byte);
                if last_inline == LastInline::NonEmptyStr {
                    if let Some(Inline::Str(last)) = inner.0.last_mut() {
                        last.push_str(slice);
                    }
                } else {
                    inner.0.push(Inline::Str(text_from(slice)));
                    last_inline = LastInline::NonEmptyStr;
                }
            }
            KindTag::Other
                if tok.span.is_source()
                    && is_plain_other_payload(
                        tok.raw_payload(),
                        tokens,
                        pos,
                        false,
                        false,
                        code_text,
                    ) =>
            {
                let start_byte = tok.span.byte_start();
                let (next_pos, end_byte) = coalesce_plain_text(
                    tokens,
                    pos + 1,
                    start_byte + tok.span.len(),
                    false,
                    false,
                    code_text,
                );
                pos = next_pos;
                let slice = input.at(start_byte..end_byte);
                if last_inline == LastInline::NonEmptyStr {
                    if let Some(Inline::Str(last)) = inner.0.last_mut() {
                        last.push_str(slice);
                    }
                } else {
                    inner.0.push(Inline::Str(text_from(slice)));
                    last_inline = LastInline::NonEmptyStr;
                }
            }
            _ => return None,
        }
    }
    None
}

#[inline]
fn scan_plain_code_group<'a>(
    tokens: &[Tok],
    input: &'a str,
    start_pos: usize,
) -> Option<(usize, usize, &'a str)> {
    let mut pos = start_pos;
    let mut extra_bumps = 0usize;
    let first = tokens.get(pos)?;
    if first.tag() == KindTag::Close && first.span.len() == 1 {
        return Some((pos, 0, ""));
    }
    if !first.span.is_source() {
        return None;
    }
    let start_byte = first.span.byte_start();
    let mut expected_byte = start_byte;
    while let Some(&tok) = tokens.get(pos) {
        if tok.tag() == KindTag::Close && tok.span.len() == 1 {
            return Some((pos, extra_bumps, input.at(start_byte..expected_byte)));
        }
        if !tok.span.is_source() || tok.span.byte_start() != expected_byte {
            return None;
        }
        match tok.tag() {
            KindTag::Letters | KindTag::Other => {}
            KindTag::TextRun => {
                extra_bumps += tok.raw_payload() as usize * 2 - 2;
            }
            _ => return None,
        }
        expected_byte += tok.span.len();
        pos += 1;
    }
    None
}

#[inline]
fn scan_plain_url_arg<'a>(
    tokens: &[Tok],
    input: &'a str,
    start_pos: usize,
) -> Option<(usize, usize, &'a str)> {
    if let Some(&tok) = tokens.get(start_pos)
        && tok.tag() == KindTag::Verb
        && tok.span.is_source()
        && tok.raw_payload() == 0
        && tokens
            .get(start_pos + 1)
            .is_some_and(|close| close.tag() == KindTag::Close && close.span.len() == 1)
    {
        let s = tok.span.byte_start();
        let url_slice = input.at(s..s + tok.span.len());
        for &b in url_slice.as_bytes() {
            if b == b'\\' {
                return None;
            }
        }
        return Some((start_pos + 1, 0, url_slice));
    }
    scan_plain_arg_text(tokens, input, start_pos)
}

#[inline]
fn scan_plain_arg_text<'a>(
    tokens: &[Tok],
    input: &'a str,
    start_pos: usize,
) -> Option<(usize, usize, &'a str)> {
    let mut pos = start_pos;
    let mut extra_bumps = 0usize;
    let first = tokens.get(pos)?;
    if first.tag() == KindTag::Close && first.span.len() == 1 {
        return Some((pos, 0, ""));
    }
    if !first.span.is_source() {
        return None;
    }
    let start_byte = first.span.byte_start();
    let mut expected_byte = start_byte;
    while let Some(&tok) = tokens.get(pos) {
        if tok.tag() == KindTag::Close && tok.span.len() == 1 {
            return Some((pos, extra_bumps, input.at(start_byte..expected_byte)));
        }
        if !tok.span.is_source() || tok.span.byte_start() != expected_byte {
            return None;
        }
        match tok.tag() {
            KindTag::Letters
            | KindTag::Other
            | KindTag::Space
            | KindTag::Newline
            | KindTag::Tilde
            | KindTag::Sup
            | KindTag::Sub
            | KindTag::Tab => {}
            KindTag::TextRun => {
                extra_bumps += tok.raw_payload() as usize * 2 - 2;
            }
            _ => return None,
        }
        expected_byte += tok.span.len();
        pos += 1;
    }
    None
}

/// Moves the spaces at the ends of `content` out of the element, as the
/// `extractSpaces` rule of Pandoc does for `\emph{ x }`, leaving `content`
/// empty with capacity intact for scratch reuse.
pub fn push_extracting_spaces_from(
    out: &mut Inlines,
    content: &mut Inlines,
    wrap: impl FnOnce(Vec<Inline>) -> Inline,
) {
    let is_space = |inline: &Inline| matches!(inline, Inline::Space | Inline::SoftBreak);
    let has_lead = content.0.first().is_some_and(is_space);
    let lead = if has_lead {
        Some(content.0.at(0).clone())
    } else {
        None
    };
    let start = usize::from(has_lead);
    let trail = if content.0.last().is_some_and(is_space) {
        content.0.pop()
    } else {
        None
    };
    let exact = if content.0.len() <= start {
        content.0.clear();
        Vec::new()
    } else if start == 0 {
        content.drain_exact()
    } else {
        let mut exact = Vec::with_capacity(content.0.len() - start);
        exact.extend(content.0.drain(start..));
        content.0.clear();
        exact
    };
    if let Some(space) = lead {
        out.push(space);
    }
    out.push(wrap(exact));
    if let Some(space) = trail {
        out.push(space);
    }
}
