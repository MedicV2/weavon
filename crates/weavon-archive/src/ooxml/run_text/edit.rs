use std::ops::Range;

use super::{PieceKind, Run, RunPiece, RunText, Tags, TextElement, XML_SPACE};
use crate::xml::{Splice, SpliceError, Splices, escape_xml_text};
use weavon_core::shared::xml_scan;

/// Text split at its symbol characters. `head` is the text before the first
/// symbol, and each `tail` item is a symbol with the text after it.
struct Split<T> {
    head: T,
    tail: Vec<(&'static str, T)>,
}

impl Split<String> {
    fn push_str(&mut self, text: &str) {
        match self.tail.last_mut() {
            Some((_, last)) => last.push_str(text),
            None => self.head.push_str(text),
        }
    }
}

fn split_symbols<'t>(text: &'t str, symbols: &[(char, &'static str)]) -> Split<&'t str> {
    let local = |ch: char| {
        symbols
            .iter()
            .find(|(symbol, _)| *symbol == ch)
            .map(|&(_, local)| local)
    };
    let mut segments = text.split(|ch| local(ch).is_some());
    let head = segments.next().unwrap_or_default();
    let tail = text.chars().filter_map(local).zip(segments).collect();
    Split { head, tail }
}

#[derive(Debug, Clone)]
struct Cut {
    range: Range<usize>,
    insert: bool,
}

impl RunText {
    pub(super) fn splices(
        &self,
        part: &[u8],
        matches: &[Range<usize>],
        new: &str,
    ) -> Result<Splices, SpliceError> {
        let mut cuts: Vec<Vec<Cut>> = vec![Vec::new(); self.pieces.len()];
        for found in matches {
            let first = self
                .pieces
                .partition_point(|piece| piece.text.end <= found.start);
            let touched = self.pieces.iter().zip(&mut cuts).skip(first);
            for (idx, (piece, cuts)) in touched.enumerate() {
                if piece.text.start >= found.end {
                    break;
                }
                cuts.push(Cut {
                    range: found.start.max(piece.text.start)..found.end.min(piece.text.end),
                    insert: idx == 0 && !new.is_empty(),
                });
            }
        }
        let mut emptied: Vec<Option<bool>> = vec![None; self.runs.len()];
        for (piece, cuts) in self.pieces.iter().zip(&cuts) {
            let cut: usize = cuts.iter().map(|cut| cut.range.len()).sum();
            let gone = cut == piece.text.len() && !cuts.iter().any(|cut| cut.insert);
            if let Some(slot) = piece.kind.run().and_then(|run| emptied.get_mut(run)) {
                *slot = Some(slot.unwrap_or(true) && gone);
            }
        }
        let deleted: Vec<bool> = self
            .runs
            .iter()
            .zip(&emptied)
            .map(|(run, emptied)| run.removable && *emptied == Some(true))
            .collect();

        let mut splices = Splices::new(part.len());
        for (run, _) in self
            .runs
            .iter()
            .zip(&deleted)
            .filter(|(_, deleted)| **deleted)
        {
            splices.push(Splice {
                range: run.bytes.clone(),
                bytes: Vec::new(),
            })?;
        }
        for (piece, cuts) in self.pieces.iter().zip(&cuts) {
            let in_deleted_run = piece
                .kind
                .run()
                .is_some_and(|run| deleted.get(run) == Some(&true));
            if cuts.is_empty() || in_deleted_run {
                continue;
            }
            let insert = if cuts.iter().any(|cut| cut.insert) {
                new
            } else {
                ""
            };
            let markup = match &piece.kind {
                PieceKind::Text(element) => {
                    self.text_splices(part, piece, element, cuts, new, &mut splices)?;
                    continue;
                }
                PieceKind::RunSymbol { run } => self
                    .runs
                    .get(*run)
                    .map(|run| self.markup(&run.tags, insert))
                    .unwrap_or_default(),
                PieceKind::ParagraphSymbol { tags } => self.markup(tags, insert),
            };
            splices.push(Splice {
                range: piece.xml_bytes.clone(),
                bytes: markup.into_bytes(),
            })?;
        }
        Ok(splices)
    }

    fn text_splices(
        &self,
        part: &[u8],
        piece: &RunPiece,
        element: &TextElement,
        cuts: &[Cut],
        new: &str,
        splices: &mut Splices,
    ) -> Result<(), SpliceError> {
        let words = self.dialect.vocabulary();
        let mut edited = Split {
            head: String::new(),
            tail: Vec::new(),
        };
        let mut kept = piece.text.start;
        for cut in cuts {
            edited.push_str(self.text.get(kept..cut.range.start).unwrap_or_default());
            if cut.insert {
                let inserted = split_symbols(new, words.new_symbols);
                edited.push_str(inserted.head);
                edited.tail.extend(
                    inserted
                        .tail
                        .into_iter()
                        .map(|(local, text)| (local, text.to_owned())),
                );
            }
            kept = cut.range.end;
        }
        edited.push_str(self.text.get(kept..piece.text.end).unwrap_or_default());
        let first = edited.head.as_str();

        let content = part.get(piece.xml_bytes.clone()).unwrap_or_default();
        if !edited.tail.is_empty() {
            let bytes = self
                .runs
                .get(element.run)
                .map(|run| self.split_text(part, element, run, &edited))
                .unwrap_or_default();
            splices.push(Splice {
                range: piece.xml_bytes.clone(),
                bytes,
            })?;
        } else if content.contains(&b'<') || (content.contains(&b'>') && first.contains("]]>")) {
            splices.push(Splice {
                range: piece.xml_bytes.clone(),
                bytes: escape(first).into_bytes(),
            })?;
        } else {
            for cut in cuts {
                let at = |logical: usize| {
                    piece.xml_bytes.start + xml_offset(content, logical - piece.text.start)
                };
                splices.push(Splice {
                    range: at(cut.range.start)..at(cut.range.end),
                    bytes: if cut.insert {
                        escape(new).into_bytes()
                    } else {
                        Vec::new()
                    },
                })?;
            }
        }
        if let Some(slot) = &element.xml_space
            && self.needs_preserve(first)
        {
            let (range, bytes) = slot.edit();
            splices.push(Splice {
                range,
                bytes: bytes.to_vec(),
            })?;
        }
        Ok(())
    }

    fn split_text(
        &self,
        part: &[u8],
        element: &TextElement,
        run: &Run,
        edited: &Split<String>,
    ) -> Vec<u8> {
        let bytes = |range: &Range<usize>| part.get(range.clone()).unwrap_or_default();
        let mut close = bytes(&element.end_tag).to_vec();
        let mut reopen = Vec::new();
        if !self.dialect.vocabulary().symbols_in_run {
            close.extend_from_slice(bytes(&run.end_tag));
            reopen.extend_from_slice(bytes(&run.start_tag));
            reopen.extend_from_slice(run.properties.as_ref().map(bytes).unwrap_or_default());
        }
        let mut out = escape(&edited.head).into_bytes();
        let mut open = true;
        for (idx, (local, segment)) in edited.tail.iter().enumerate() {
            if open {
                out.extend_from_slice(&close);
                open = false;
            }
            out.extend_from_slice(run.tags.empty(local).as_bytes());
            if idx + 1 == edited.tail.len() || !segment.is_empty() {
                out.extend_from_slice(&reopen);
                out.extend_from_slice(&self.start_tag(part, element, segment));
                out.extend_from_slice(escape(segment).as_bytes());
                open = true;
            }
        }
        out
    }

    fn start_tag(&self, part: &[u8], element: &TextElement, text: &str) -> Vec<u8> {
        let start = element.start_tag.start;
        let mut tag = part
            .get(element.start_tag.clone())
            .unwrap_or_default()
            .to_vec();
        if let Some(slot) = &element.xml_space
            && self.needs_preserve(text)
        {
            let (range, bytes) = slot.edit();
            let relative = range.start - start..range.end - start;
            if relative.end <= tag.len() {
                tag.splice(relative, bytes.iter().copied());
            }
        }
        tag
    }

    fn needs_preserve(&self, text: &str) -> bool {
        self.dialect.vocabulary().preserve_space
            && (text.starts_with(XML_SPACE) || text.ends_with(XML_SPACE))
    }

    fn markup(&self, tags: &Tags, text: &str) -> String {
        let words = self.dialect.vocabulary();
        let new = split_symbols(text, words.new_symbols);
        let mut out = self.text_markup(tags, new.head);
        for (local, text) in new.tail {
            out.push_str(&tags.empty(local));
            out.push_str(&self.text_markup(tags, text));
        }
        out
    }

    fn text_markup(&self, tags: &Tags, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        let words = self.dialect.vocabulary();
        let space = if self.needs_preserve(text) {
            " xml:space=\"preserve\""
        } else {
            ""
        };
        let element = format!(
            "{}{}{}",
            tags.start(words.text, space),
            escape(text),
            tags.end(words.text)
        );
        if words.symbols_in_run {
            element
        } else {
            format!(
                "{}{element}{}",
                tags.start(words.run, ""),
                tags.end(words.run)
            )
        }
    }
}

/// A carriage return becomes a character reference, because XML 1.0 reads a
/// literal one as a line feed (XML 1.0 section 2.11).
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, line) in text.split('\r').enumerate() {
        if idx > 0 {
            out.push_str("&#13;");
        }
        escape_xml_text(line, &mut out);
    }
    out
}

fn xml_offset(content: &[u8], logical: usize) -> usize {
    let (mut xml, mut text) = (0, 0);
    while text < logical {
        let Some(rest) = content.get(xml..).filter(|rest| !rest.is_empty()) else {
            break;
        };
        let reference = rest.strip_prefix(b"&").and_then(|after| {
            let len = after.iter().position(|&b| b == b';')?;
            let name = std::str::from_utf8(after.get(..len)?).ok()?;
            let decoded = xml_scan::predefined_or_char_reference(name)?.ok()?;
            Some((len + 2, decoded.len_utf8()))
        });
        let crlf = rest.starts_with(b"\r\n").then_some((2, 1));
        let (xml_len, text_len) = reference.or(crlf).unwrap_or((1, 1));
        xml += xml_len;
        text += text_len;
    }
    xml
}
