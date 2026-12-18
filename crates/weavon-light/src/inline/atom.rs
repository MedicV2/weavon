use crate::CrateResult as Result;
use std::ops::ControlFlow::{self, Break, Continue};
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Block, Format as RawFormat, Inline, QuoteType, Target};
use weavon_core::shared;

use super::{Atom, Cursor, Matches, Parser};
use crate::Format;

impl Parser<'_> {
    pub(super) fn atom(
        &mut self,
        text: &str,
        pos: usize,
        prev: Option<char>,
        look: &mut Matches,
        depth: usize,
        top_level: bool,
    ) -> Result<Option<(usize, Inline)>> {
        let Some((prefix, rest)) = text.split_at_checked(pos) else {
            return Ok(None);
        };
        let Some(ch) = rest.chars().next() else {
            return Ok(None);
        };
        let Some(after_char) = rest.get(ch.len_utf8()..) else {
            return Ok(None);
        };
        let textile = self.format == Format::Textile;
        let haddock = self.format == Format::Haddock;
        let muse = self.format == Format::Muse;
        let t2t = self.format == Format::T2t;
        let at = Cursor {
            text,
            pos,
            prefix,
            rest,
            ch,
            after_char,
            prev,
            depth,
            top_level,
            textile,
            haddock,
            muse,
            t2t,
        };
        if let Break(atom) = self.muse_anchor(&at) {
            return Ok(atom);
        }
        if let Break(atom) = self.opml_quotes(&at) {
            return Ok(atom);
        }
        if let Break(atom) = self.muse_breaks(&at) {
            return Ok(atom);
        }
        if let Break(atom) = self.haddock_escape(&at, look) {
            return Ok(atom);
        }
        if let Break(atom) = self.entity(&at, look) {
            return Ok(atom);
        }
        if let Break(atom) = self.textile_glyphs(&at, look) {
            return Ok(atom);
        }
        if let Break(atom) = self.code_span(&at, look) {
            return Ok(atom);
        }
        if let Break(atom) = self.haddock_markup(&at, look) {
            return Ok(atom);
        }
        if let Break(atom) = self.t2t_emphasis(&at) {
            return Ok(atom);
        }
        if let Break(atom) = self.t2t_macro_value(&at)? {
            return Ok(atom);
        }
        if let Break(atom) = self.t2t_verbatim(&at, look) {
            return Ok(atom);
        }
        if let Break(atom) = self.note_reference(&at, look) {
            return Ok(atom);
        }
        if let Break(atom) = self.textile_link(&at, look)? {
            return Ok(atom);
        }
        if let Break(atom) = self.textile_image(&at, look) {
            return Ok(atom);
        }
        if let Break(atom) = self.muse_link(&at, look)? {
            return Ok(atom);
        }
        if let Break(atom) = self.t2t_link(&at, look)? {
            return Ok(atom);
        }
        if let Break(atom) = self.t2t_bare_url(&at) {
            return Ok(atom);
        }
        if let Break(atom) = self.textile_tt(&at, look) {
            return Ok(atom);
        }
        if let Break(atom) = self.muse_raw_tag(&at, look) {
            return Ok(atom);
        }
        if let Break(atom) = self.muse_literal(&at, look) {
            return Ok(atom);
        }
        self.angle(&at, look)
    }

    fn opml_quotes(&self, at: &Cursor<'_>) -> ControlFlow<Atom> {
        let Cursor {
            pos,
            rest,
            ch,
            after_char,
            prev,
            ..
        } = *at;
        if self.format == Format::Opml && self.smart() && rest.starts_with("\"\"") {
            return Break(Some((
                pos + 2,
                Inline::Quoted(QuoteType::DoubleQuote, Vec::new()),
            )));
        }
        if self.format == Format::Opml
            && self.smart()
            && ch == '\''
            && prev.is_some_and(char::is_alphanumeric)
            && after_char.starts_with(char::is_alphanumeric)
        {
            return Break(Some((
                pos + 1,
                Inline::Str(weavon_core::shared::text_from("’")),
            )));
        }
        Continue(())
    }

    fn entity(&self, at: &Cursor<'_>, look: &mut Matches) -> ControlFlow<Atom> {
        let Cursor {
            text,
            pos,
            ch,
            haddock,
            t2t,
            ..
        } = *at;
        if self.decode_entities
            && ch == '&'
            && !t2t
            && let Some(end) = look.next(';', pos + 1)
            && end - pos <= 40
        {
            let name = weavon_core::shared::str_range(text, pos + 1, end);
            let entity = if let Some(number) = name.strip_prefix('#') {
                number
                    .strip_prefix(['x', 'X'])
                    .map_or_else(
                        || shared::numeric_entity(number, false),
                        |hex| shared::numeric_entity(hex, true),
                    )
                    .map(|c| {
                        let mut buf = [0u8; 4];
                        weavon_core::shared::text_from(c.encode_utf8(&mut buf))
                    })
            } else if haddock {
                None
            } else {
                shared::named_entity(name).map(weavon_ast::Text::new)
            };
            if let Some(entity) = entity {
                return Break(Some((end + 1, Inline::Str(entity))));
            }
        }
        Continue(())
    }

    fn code_span(&self, at: &Cursor<'_>, look: &mut Matches) -> ControlFlow<Atom> {
        let Cursor {
            text,
            pos,
            ch,
            textile,
            muse,
            ..
        } = *at;
        // Find the first closer for each atomic delimiter with a forward cursor.
        if (textile && ch == '@' || muse && ch == '=')
            && let Some(end) = look.next(ch, pos + 1)
            && end > pos + 1
            && look.next('\n', pos + 1).is_none_or(|line| line > end)
        {
            return Break(Some((
                end + 1,
                Inline::code(
                    Attr::default(),
                    weavon_core::shared::text_from(weavon_core::shared::str_range(
                        text,
                        pos + 1,
                        end,
                    )),
                ),
            )));
        }
        Continue(())
    }

    fn note_reference(&self, at: &Cursor<'_>, look: &mut Matches) -> ControlFlow<Atom> {
        let Cursor {
            text,
            pos,
            ch,
            textile,
            muse,
            ..
        } = *at;
        if (ch == '[' && (textile || muse) || ch == '{' && muse)
            && let Some(end) = look.next(if ch == '[' { ']' } else { '}' }, pos + 1)
        {
            let name = weavon_core::shared::str_range(text, pos + 1, end);
            let key = if muse { text.at(pos..=end) } else { name };
            if !name.is_empty()
                && name.bytes().all(|c| c.is_ascii_digit())
                && self.notes.contains_key(key)
            {
                return Break(Some((
                    end + 1,
                    Inline::Note(vec![Block::raw_block(
                        RawFormat::new(""),
                        weavon_core::shared::text_from(key),
                    )]),
                )));
            }
        }
        Continue(())
    }

    fn angle(&mut self, at: &Cursor<'_>, look: &mut Matches) -> Result<Atom> {
        let Cursor {
            text,
            pos,
            ch,
            depth,
            textile,
            haddock,
            ..
        } = *at;
        if ch == '<'
            && let Some(end) = look.next('>', pos + 1)
        {
            let body = weavon_core::shared::str_range(text, pos + 1, end);
            if haddock
                && !body.is_empty()
                && !body.starts_with("<<<")
                && look.next('\n', pos + 1).is_none_or(|line| line > end)
            {
                let image = body.starts_with('<')
                    && weavon_core::shared::str_from(text, end + 1).starts_with('>');
                let body = if image {
                    body.get(1..).unwrap_or_default()
                } else {
                    body
                };
                if look
                    .next('<', pos + 1 + usize::from(image))
                    .is_some_and(|next| next < end)
                {
                    return Ok(None);
                }
                let (url, label) = body.split_once(char::is_whitespace).unwrap_or((body, body));
                if !url.is_empty() && !url.contains('<') {
                    let label = if image && label == url {
                        ""
                    } else {
                        label.trim()
                    };
                    let xs = if !image && label == url {
                        vec![Inline::Str(weavon_core::shared::text_from(url))]
                    } else {
                        self.parse_unresolved(label, depth + 1, true)?
                    };
                    let node = if image {
                        Inline::image(
                            Attr::default(),
                            xs,
                            Target::new(url, if label.is_empty() { url } else { label }),
                        )
                    } else {
                        Inline::link(Attr::default(), xs, Target::new(url, url))
                    };
                    return Ok(Some((end + 1 + usize::from(image), node)));
                }
            }
            if textile
                && body
                    .trim_start_matches('/')
                    .starts_with(|c: char| c.is_ascii_alphabetic() || c == '!')
                && look.next('<', pos + 1).is_none_or(|next| next > end)
            {
                return Ok(Some((
                    end + 1,
                    Inline::raw_inline(
                        RawFormat::new("html"),
                        weavon_core::shared::text_from(text.at(pos..=end)),
                    ),
                )));
            }
        }
        Ok(None)
    }
}
