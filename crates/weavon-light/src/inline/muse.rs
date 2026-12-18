use crate::CrateResult as Result;
use std::ops::ControlFlow::{self, Break, Continue};
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Format as RawFormat, Inline, MathType, Target};

use super::{Atom, Cursor, MUSE_RAW_TAGS, Matches, Parser, advance, is_image, muse_literal_open};

impl Parser<'_> {
    pub(super) fn muse_anchor(&self, at: &Cursor<'_>) -> ControlFlow<Atom> {
        let Cursor {
            pos,
            rest,
            ch,
            after_char,
            prev,
            depth,
            muse,
            ..
        } = *at;
        if muse && self.anchor_depth == Some(depth) && ch == '#' && (pos == 0 || prev == Some('\n'))
        {
            let end = after_char
                .find(char::is_whitespace)
                .unwrap_or(after_char.len());
            if let Some((id, tail)) = after_char.split_at_checked(end)
                && !id.is_empty()
            {
                let tail = tail.trim_start_matches([' ', '\t']);
                return Break(Some((
                    pos + rest.len() - tail.len(),
                    Inline::span(Attr::new(id, vec![], vec![]), vec![]),
                )));
            }
        }
        Continue(())
    }

    pub(super) fn muse_breaks(&self, at: &Cursor<'_>) -> ControlFlow<Atom> {
        let Cursor {
            text,
            pos,
            rest,
            muse,
            ..
        } = *at;
        if muse && rest.starts_with("~~") {
            return Break(Some((
                pos + 2,
                Inline::Str(weavon_core::shared::text_from("\u{a0}")),
            )));
        }
        if muse && let Some(after) = rest.strip_prefix("<br>") {
            let end = pos + 4;
            let after = after.trim_start_matches([' ', '\t', '\r']);
            let end = after
                .strip_prefix('\n')
                .map_or(end, |tail| text.len() - tail.len());
            return Break(Some((end, Inline::LineBreak)));
        }
        Continue(())
    }

    pub(super) fn muse_link(
        &mut self,
        at: &Cursor<'_>,
        look: &mut Matches,
    ) -> Result<ControlFlow<Atom>> {
        let Cursor {
            text,
            pos,
            rest,
            depth,
            muse,
            ..
        } = *at;
        if muse
            && rest.starts_with("[[")
            && let Some(end) = look.next(']', pos + 2)
        {
            let source = weavon_core::shared::str_range(text, pos + 2, end);
            let (url, force_link) = source
                .strip_prefix("URL:")
                .map_or((source, false), |url| (url, true));
            let tail = weavon_core::shared::str_from(text, end + 1);
            let mut label = None;
            let mut finish = end + 1;
            if tail.starts_with('[')
                && let Some(close) = look.next(']', end + 2)
            {
                label = Some(weavon_core::shared::str_range(text, end + 2, close));
                finish = close + 1;
            }
            if weavon_core::shared::str_from(text, finish).starts_with(']') {
                let target = Target::new(url, "");
                let x = if !force_link && is_image(url) {
                    let label = self.parse_unresolved(label.unwrap_or(""), depth + 1, true)?;
                    Inline::image(Attr::default(), label, target)
                } else {
                    let label = match label {
                        Some(label) => self.parse_unresolved(label, depth + 1, true)?,
                        None => vec![Inline::Str(weavon_core::shared::text_from(url))],
                    };
                    Inline::link(Attr::default(), label, target)
                };
                return Ok(Break(Some((finish + 1, x))));
            }
        }
        Ok(Continue(()))
    }

    pub(super) fn muse_raw_tag(
        &mut self,
        at: &Cursor<'_>,
        look: &mut Matches,
    ) -> ControlFlow<Atom> {
        let Cursor {
            text,
            pos,
            rest,
            ch,
            depth,
            muse,
            ..
        } = *at;
        if muse
            && ch == '<'
            && let Some((index, (open, close))) = MUSE_RAW_TAGS
                .iter()
                .enumerate()
                .find(|(_, (open, _))| rest.starts_with(open))
        {
            let (positions, cursor) = look.muse_raw_closers.at_mut(index);
            let start = pos + open.len();
            let Some(end) = advance(positions, cursor, start) else {
                if let Some(scan) = self.scan.as_mut().filter(|_| depth == 0) {
                    scan.raw.push((pos, index));
                }
                return Break(None);
            };
            if let Some(scan) = self.scan.as_mut().filter(|_| depth == 0) {
                scan.pairs.push((pos, end + close.len()));
            }
            let value =
                weavon_core::shared::text_from(weavon_core::shared::str_range(text, start, end));
            let x = match *open {
                "<code>" => Inline::code(Attr::default(), value),
                "<math>" => Inline::Math(MathType::InlineMath, value),
                _ => Inline::Str(value),
            };
            return Break(Some((end + close.len(), x)));
        }
        Continue(())
    }

    pub(super) fn muse_literal(&self, at: &Cursor<'_>, look: &mut Matches) -> ControlFlow<Atom> {
        let Cursor {
            text,
            pos,
            rest,
            muse,
            ..
        } = *at;
        if muse
            && rest.starts_with("<literal")
            && let Some(end) = look.next('>', pos + 8)
            && look.next('<', pos + 8).is_none_or(|next| next > end)
            && let Some((format, _)) = muse_literal_open(text.at(pos..=end))
        {
            let (positions, cursor) = &mut look.muse_literal_closers;
            if let Some(close) = advance(positions, cursor, end + 1) {
                return Break(Some((
                    close + "</literal>".len(),
                    Inline::raw_inline(
                        RawFormat::new(format),
                        weavon_core::shared::text_from(weavon_core::shared::str_range(
                            text,
                            end + 1,
                            close,
                        )),
                    ),
                )));
            }
        }
        Continue(())
    }
}
