use crate::CrateResult as Result;
use std::ops::ControlFlow::{self, Break, Continue};
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Inline, Target};
use weavon_core::Extension;

use super::{Atom, Cursor, Matches, Parser, attributes};

impl Parser<'_> {
    pub(super) fn textile_glyphs(&self, at: &Cursor<'_>, look: &mut Matches) -> ControlFlow<Atom> {
        let Cursor {
            text,
            pos,
            prefix,
            rest,
            ch,
            after_char,
            prev,
            textile,
            ..
        } = *at;
        if textile {
            if rest.starts_with("__*") && look.next_underscores(pos + 2).is_none() {
                return Break(Some((pos + 2, Inline::Emph(Vec::new()))));
            }
            for (pattern, symbol) in [("(tm)", "™"), ("(r)", "®"), ("(c)", "©")] {
                if rest
                    .get(..pattern.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(pattern))
                {
                    return Break(Some((
                        pos + pattern.len(),
                        Inline::Str(weavon_core::shared::text_from(symbol)),
                    )));
                }
            }
            if ch.is_ascii_uppercase() && !prev.is_some_and(char::is_alphanumeric) {
                let len = rest.bytes().take_while(u8::is_ascii_uppercase).count();
                if len >= 2
                    && weavon_core::shared::str_from(rest, len).starts_with('(')
                    && let Some(end) = look.next(')', pos + len + 1)
                    && !weavon_core::shared::str_range(text, pos + len + 1, end)
                        .contains(['(', '\n'])
                {
                    return Break(Some((
                        end + 1,
                        Inline::Str(weavon_core::shared::text_owned(weavon_data::concat3(
                            weavon_core::shared::str_to(rest, len),
                            " ",
                            text.at(pos + len..=end),
                        ))),
                    )));
                }
            }
            if self.smart() {
                if ch == '-'
                    && prefix.ends_with('.')
                    && weavon_core::shared::str_from(rest, 1)
                        .starts_with(|c: char| c.is_ascii_digit())
                {
                    return Break(Some((
                        pos + 1,
                        Inline::Str(weavon_core::shared::text_from("–")),
                    )));
                }
                if rest.starts_with("...") {
                    return Break(Some((
                        pos + 3,
                        Inline::Str(weavon_core::shared::text_from("…")),
                    )));
                }
                if rest.starts_with("--") {
                    let (len, dash) = if self.options.extensions.contains(Extension::OldDashes) {
                        (2, "—")
                    } else if rest.starts_with("---") {
                        (3, "—")
                    } else {
                        (2, "–")
                    };
                    return Break(Some((
                        pos + len,
                        Inline::Str(weavon_core::shared::text_from(dash)),
                    )));
                }
                if ch == '\''
                    && (prev.is_some_and(char::is_alphanumeric)
                        && after_char.starts_with(char::is_alphanumeric)
                        || rest.starts_with("'("))
                {
                    return Break(Some((
                        pos + 1,
                        Inline::Str(weavon_core::shared::text_from("’")),
                    )));
                }
            }
            if rest.starts_with("==")
                && let Some(end) = look.next_equals(pos + 2)
            {
                return Break(Some((
                    end + 2,
                    Inline::Str(weavon_core::shared::text_from(
                        weavon_core::shared::str_range(text, pos + 2, end),
                    )),
                )));
            }
        }
        Continue(())
    }

    pub(super) fn textile_link(
        &mut self,
        at: &Cursor<'_>,
        look: &mut Matches,
    ) -> Result<ControlFlow<Atom>> {
        let Cursor {
            text,
            pos,
            rest,
            ch,
            depth,
            textile,
            ..
        } = *at;
        let bracket_link = textile && rest.starts_with("[\"");
        if textile
            && (ch == '"' || bracket_link)
            && let Some(start) = pos.checked_add(1 + usize::from(bracket_link))
            && let Some(end) = look.next('"', start)
            && let Some(url) = weavon_core::shared::str_from(text, end + 1).strip_prefix(':')
            && url.starts_with(|c: char| !c.is_whitespace())
        {
            let len = url.find(char::is_whitespace).unwrap_or(url.len());
            let len = if bracket_link {
                look.next(']', end + 2)
                    .map_or(len, |close| (close - end - 2).min(len))
            } else {
                len
            };
            let target = weavon_core::shared::str_to(url, len)
                .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']']);
            if !target.is_empty() {
                let url = self.links.get(target).copied().unwrap_or(target);
                let label = weavon_core::shared::str_range(text, start, end);
                let xs = if label == "$" {
                    vec![Inline::Str(weavon_core::shared::text_from(url))]
                } else {
                    self.parse_unresolved(label, depth + 1, true)?
                };
                return Ok(Break(Some((
                    end + 2
                        + target.len()
                        + usize::from(
                            bracket_link
                                && target.len() == len
                                && weavon_core::shared::str_from(text, end + 2 + len)
                                    .starts_with(']'),
                        ),
                    Inline::link(Attr::default(), xs, Target::new(url, "")),
                ))));
            }
        }
        Ok(Continue(()))
    }

    pub(super) fn textile_image(&self, at: &Cursor<'_>, look: &mut Matches) -> ControlFlow<Atom> {
        let Cursor {
            text,
            pos,
            ch,
            textile,
            ..
        } = *at;
        if textile
            && ch == '!'
            && let Some(end) = look.next('!', pos + 1)
            && let Some(body) = text.get(pos + 1..end)
        {
            let (_, body) = attributes(body);
            let (url, alt) = body
                .split_once('(')
                .map_or((body, ""), |(url, alt)| (url, alt.trim_end_matches(')')));
            if !url.is_empty() && !url.contains(char::is_whitespace) {
                let mut result = Inline::image(
                    Attr::default(),
                    vec![Inline::Str(weavon_core::shared::text_from(alt))],
                    Target::new(url, alt),
                );
                let mut end = end + 1;
                if let Some(url) = weavon_core::shared::str_from(text, end).strip_prefix(':') {
                    let url = url.split_whitespace().next().unwrap_or("");
                    let link = url.trim_end_matches(['.', ',', ';']);
                    if !link.is_empty() {
                        result = Inline::link(Attr::default(), vec![result], Target::new(link, ""));
                        end += link.len() + 1;
                    }
                }
                return Break(Some((end, result)));
            }
        }
        Continue(())
    }

    pub(super) fn textile_tt(&self, at: &Cursor<'_>, look: &mut Matches) -> ControlFlow<Atom> {
        let Cursor {
            text,
            pos,
            rest,
            textile,
            ..
        } = *at;
        if textile
            && let Some(value) = rest.strip_prefix("<tt>")
            && let Some(end) = look.next('<', pos + "<tt>".len())
            && weavon_core::shared::str_from(text, end).starts_with("</tt>")
        {
            let value = weavon_core::shared::str_to(value, end - pos - "<tt>".len());
            return Break(Some((
                end + "</tt>".len(),
                Inline::code(Attr::default(), weavon_core::shared::text_from(value)),
            )));
        }
        Continue(())
    }
}
