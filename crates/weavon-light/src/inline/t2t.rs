use crate::CrateResult as Result;
use std::ops::ControlFlow::{self, Break, Continue};
use weavon_ast::{Attr, Format as RawFormat, Inline, Target};

use super::{Atom, Cursor, Mark, Matches, Parser, is_image, markup_space, t2t_macro};

impl Parser<'_> {
    pub(super) fn t2t_emphasis(&self, at: &Cursor<'_>) -> ControlFlow<Atom> {
        let Cursor {
            pos,
            rest,
            ch,
            prev,
            t2t,
            ..
        } = *at;
        if t2t && matches!(ch, '*' | '/' | '_' | '-') && !prev.is_some_and(|c| c == ch) {
            let run = rest.bytes().take_while(|&c| c == ch as u8).count();
            if run >= 5 {
                let mark = match ch {
                    '*' => Mark::Strong,
                    '/' => Mark::Emph,
                    '_' => Mark::Underline,
                    _ => Mark::Strike,
                };
                let next = weavon_core::shared::str_from(rest, run).trim_start_matches([' ', '\t']);
                let second = if next.len() < rest.len() - run {
                    next.bytes().take_while(|&c| c == ch as u8).count()
                } else {
                    0
                };
                let punctuation = next
                    .chars()
                    .next()
                    .filter(|c| !c.is_alphanumeric() && !c.is_whitespace() && *c != ch);
                let attached = punctuation.map_or(0, |p| {
                    weavon_core::shared::str_from(next, p.len_utf8())
                        .bytes()
                        .take_while(|&c| c == ch as u8)
                        .count()
                });
                let (end, xs) = if second >= 3 {
                    let end = rest.len() - next.len() + second;
                    (
                        end,
                        vec![
                            Inline::Str(weavon_core::shared::text_from(
                                weavon_core::shared::str_range(rest, 2, run),
                            )),
                            Inline::Space,
                            Inline::Str(weavon_core::shared::text_from(
                                weavon_core::shared::str_to(next, second - 2),
                            )),
                        ],
                    )
                } else if attached >= 3 && next.len() == rest.len() - run {
                    let end = run + punctuation.map_or(0, char::len_utf8) + attached;
                    (
                        end,
                        vec![Inline::Str(weavon_core::shared::text_from(
                            weavon_core::shared::str_range(rest, 2, end - 2),
                        ))],
                    )
                } else {
                    (
                        run,
                        vec![Inline::Str(weavon_core::shared::text_from(
                            weavon_core::shared::str_range(rest, 2, run - 2),
                        ))],
                    )
                };
                return Break(Some((pos + end, mark.wrap(Attr::default(), xs))));
            }
        }
        Continue(())
    }

    pub(super) fn t2t_macro_value(&mut self, at: &Cursor<'_>) -> Result<ControlFlow<Atom>> {
        let Cursor { pos, rest, .. } = *at;
        if let Some(values) = self.t2t_macros
            && let Some((name, len)) = t2t_macro(rest)
        {
            let value = weavon_ast::match_name! { name,
                "infile" => &values.input,
                "outfile" => &values.output,
                "date" => &values.date,
                "mtime" => &values.mtime,
                _ => return Ok(Break(None)),
            };
            self.budget = self
                .budget
                .checked_sub(value.len())
                .ok_or_else(|| crate::app_err("The input expands to too much text."))?;
            return Ok(Break(Some((
                pos + len,
                Inline::Str(weavon_core::shared::text_from(value)),
            ))));
        }
        Ok(Continue(()))
    }

    pub(super) fn t2t_verbatim(&self, at: &Cursor<'_>, look: &mut Matches) -> ControlFlow<Atom> {
        let Cursor {
            text,
            pos,
            rest,
            ch,
            prev,
            t2t,
            ..
        } = *at;
        if t2t
            && prev.is_none_or(markup_space)
            && (rest.starts_with("``") || rest.starts_with("\"\"") || rest.starts_with("''"))
            && let Some(end) = look.raw_close(ch, pos + 3)
            && look.next('\n', pos + 2).is_none_or(|line| line > end)
            && !weavon_core::shared::str_range(text, pos + 2, end).starts_with(char::is_whitespace)
            && !weavon_core::shared::str_range(text, pos + 2, end).ends_with(char::is_whitespace)
        {
            let body = weavon_core::shared::str_range(text, pos + 2, end);
            let node = match ch {
                '`' => Inline::code(Attr::default(), weavon_core::shared::text_from(body)),
                '\'' => {
                    Inline::raw_inline(RawFormat::new("html"), weavon_core::shared::text_from(body))
                }
                _ => Inline::Str(weavon_core::shared::text_from(body)),
            };
            return Break(Some((end + 2, node)));
        }
        Continue(())
    }

    pub(super) fn t2t_link(
        &mut self,
        at: &Cursor<'_>,
        look: &mut Matches,
    ) -> Result<ControlFlow<Atom>> {
        let Cursor {
            text,
            pos,
            rest,
            ch,
            prev,
            depth,
            t2t,
            ..
        } = *at;
        if t2t
            && prev.is_none_or(markup_space)
            && rest.starts_with("[[")
            && let Some(end) = look.next(']', pos + 2)
            && let Some(path) = text.get(pos + 2..end).filter(|path| is_image(path))
            && let Some(url) = weavon_core::shared::str_from(text, end + 1).strip_prefix(' ')
            && let Some(close) = look.next(']', end + 2)
            && let Some(url) = url
                .get(..close - end - 2)
                .filter(|url| !url.is_empty() && !url.contains(char::is_whitespace))
        {
            let image = Inline::image(Attr::default(), vec![], Target::new(path, ""));
            return Ok(Break(Some((
                close + 1,
                Inline::link(Attr::default(), vec![image], Target::new(url, "")),
            ))));
        }
        if t2t
            && prev.is_none_or(markup_space)
            && ch == '['
            && let Some(end) = look.next(']', pos + 1)
            && look.next('[', pos + 1).is_none_or(|next| next > end)
        {
            let body = weavon_core::shared::str_range(text, pos + 1, end);
            if let Some((label, url)) = body.rsplit_once(' ').filter(|(label, url)| {
                !label.is_empty()
                    && !label.starts_with(char::is_whitespace)
                    && url.starts_with(|c: char| c.is_ascii_alphabetic() || "/#.".contains(c))
                    && !label.contains(['[', '\n'])
            }) {
                let mut xs = self.parse_unresolved(label, depth + 1, false)?;
                if label.ends_with(char::is_whitespace) {
                    xs.push(Inline::Space);
                }
                return Ok(Break(Some((
                    end + 1,
                    Inline::link(Attr::default(), xs, Target::new(url, "")),
                ))));
            }
            if !body.contains(char::is_whitespace) && is_image(body) {
                return Ok(Break(Some((
                    end + 1,
                    Inline::image(Attr::default(), vec![], Target::new(body, "")),
                ))));
            }
        }
        Ok(Continue(()))
    }

    pub(super) fn t2t_bare_url(&self, at: &Cursor<'_>) -> ControlFlow<Atom> {
        let Cursor {
            pos,
            rest,
            ch,
            prev,
            top_level,
            t2t,
            ..
        } = *at;
        if t2t
            && top_level
            && prev.is_none_or(char::is_whitespace)
            && (rest.starts_with("https://")
                || rest.starts_with("http://")
                || rest.starts_with("ftp://")
                || ch.is_ascii_alphanumeric())
        {
            let word = rest
                .split(|c: char| c.is_whitespace() || c == ']')
                .next()
                .unwrap_or("");
            let url = word.trim_end_matches([')', ']']);
            if url.starts_with("https://")
                || url.starts_with("http://")
                || url.starts_with("ftp://")
            {
                let url = if let Some((base, fragment)) = url.rsplit_once('#') {
                    let prefix = fragment
                        .bytes()
                        .take_while(|byte| byte.is_ascii_alphanumeric() || b"_.,".contains(byte))
                        .count();
                    weavon_core::shared::str_to(url, base.len() + 1 + prefix)
                } else {
                    url
                };
                return Break(Some((
                    pos + url.len(),
                    Inline::link(
                        Attr::default(),
                        vec![Inline::Str(weavon_core::shared::text_from(url))],
                        Target::new(url, ""),
                    ),
                )));
            }
            let host = url.get(..3);
            let web_host = host.is_some_and(|host| host.eq_ignore_ascii_case("www"))
                && weavon_core::shared::str_from(url, 3)
                    .trim_start_matches(|c: char| c.is_ascii_digit())
                    .starts_with('.');
            let ftp_host = host.is_some_and(|host| host.eq_ignore_ascii_case("ftp"))
                && weavon_core::shared::str_from(url, 3).starts_with('.');
            if (web_host || ftp_host) && url.len() > 4 {
                return Break(Some((
                    pos + url.len(),
                    Inline::link(
                        Attr::default(),
                        vec![Inline::Str(weavon_core::shared::text_from(url))],
                        Target::new(url, ""),
                    ),
                )));
            }
            let url = url.trim_end_matches(['.', ',', ';']);
            if let Some((user, host)) = url.split_once('@')
                && !user.is_empty()
                && host.contains('.')
                && !host.starts_with('.')
            {
                return Break(Some((
                    pos + url.len(),
                    Inline::link(
                        Attr::default(),
                        vec![Inline::Str(weavon_core::shared::text_owned(
                            weavon_data::concat2("mailto:", url),
                        ))],
                        Target::new(url, ""),
                    ),
                )));
            }
        }
        Continue(())
    }
}
