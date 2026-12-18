use std::borrow::Cow;
use std::ops::Range;

use weavon_archive::ooxml::{
    Dialect, RunPiece, RunText, RunTextError, extract_run_text_with_namespaces,
};
use weavon_archive::xml::escape_xml_text;
use weavon_core::shared::xml_scan::{self, Attributes, Kind, Scanner};

use super::error::DocxEditError;
use super::output::Sink;

/// The characters that an application can drop at the ends of a text
/// element without `xml:space="preserve"` (XML 1.0 sections 2.3 and 2.10).
const XML_SPACE: [char; 4] = [' ', '\t', '\n', '\r'];

const TEXT_BYTES_PER_PUSH: usize = 4 << 10;

#[derive(Debug)]
pub(super) struct Runs {
    scope: Range<usize>,
    run_text: RunText,
    paragraphs: Vec<OwnText>,
}

#[derive(Debug, Default, Clone)]
struct OwnText {
    text: String,
    segments: Vec<Segment>,
}

#[derive(Debug, Clone)]
struct Segment {
    own: Range<usize>,
    run_text_start: usize,
}

#[derive(Debug)]
pub(super) struct Cut<'a> {
    range: Range<usize>,
    insert: &'a str,
}

pub(super) struct Cuts<'a>(Vec<Cut<'a>>);

impl<'a> From<Vec<Cut<'a>>> for Cuts<'a> {
    fn from(mut cuts: Vec<Cut<'a>>) -> Self {
        cuts.sort_by_key(|cut| cut.range.start);
        Cuts(cuts)
    }
}

pub(super) struct Group<'a> {
    pub(super) paragraphs: Range<usize>,
    ranges: &'a [Range<usize>],
}

struct PieceCut<'a> {
    piece: usize,
    range: Range<usize>,
    insert: Option<&'a str>,
}

#[derive(Debug, Clone, Copy)]
enum Atom<'a> {
    Text(&'a str),
    Tab,
    Break,
}

pub(super) fn groups(ranges: &[Range<usize>]) -> Vec<Group<'_>> {
    let mut groups: Vec<Range<usize>> = Vec::new();
    let mut end = 0;
    for (at, range) in ranges.iter().enumerate() {
        match groups.last_mut() {
            Some(group) if range.start < end => group.end = at + 1,
            _ => {
                groups.push(at..at + 1);
                end = range.end;
            }
        }
    }
    groups
        .into_iter()
        .map(|paragraphs| Group {
            ranges: ranges.get(paragraphs.clone()).unwrap_or_default(),
            paragraphs,
        })
        .collect()
}

impl Runs {
    pub(super) fn read(
        part: &[u8],
        path: &str,
        tree: &super::scan::PartTree,
        group: &Group<'_>,
    ) -> Result<Self, DocxEditError> {
        let paragraphs = group.ranges;
        let scope = paragraphs.first().cloned().unwrap_or_default();
        let run_text = extract_run_text_with_namespaces(
            part,
            scope.clone(),
            Dialect::Word,
            &tree.bindings(scope.start),
        )
        .map_err(|error| {
            let (offset, detail) = match error {
                RunTextError::Syntax { offset, detail } => (offset, detail.to_owned()),
                other => (scope.start, other.to_string()),
            };
            DocxEditError::MalformedPart {
                part: path.to_owned(),
                offset,
                detail,
            }
        })?;
        let mut own = vec![OwnText::default(); paragraphs.len()];
        let end = |at: usize| paragraphs.get(at).map_or(0, |range| range.end);
        let mut open: Vec<usize> = Vec::new();
        let mut next = 0;
        for piece in run_text.pieces() {
            let start = piece.xml_bytes.start;
            while let Some(range) = paragraphs.get(next)
                && range.start <= start
            {
                while open.last().is_some_and(|&at| end(at) <= range.start) {
                    open.pop();
                }
                open.push(next);
                next += 1;
            }
            while open.last().is_some_and(|&at| end(at) <= start) {
                open.pop();
            }
            if let Some(text) = open.last().and_then(|&at| own.get_mut(at)) {
                text.push(run_text.text(), piece);
            }
        }
        Ok(Runs {
            scope,
            run_text,
            paragraphs: own,
        })
    }

    pub(super) fn text(&self, at: usize) -> &str {
        self.paragraphs.get(at).map_or("", |own| own.text.as_str())
    }

    pub(super) fn segments(&self, at: usize) -> impl Iterator<Item = Range<usize>> + '_ {
        self.paragraphs
            .get(at)
            .into_iter()
            .flat_map(|own| own.segments.iter().map(|segment| segment.own.clone()))
    }

    pub(super) fn position(&self, at: usize, offset: usize) -> Option<usize> {
        let own = self.paragraphs.get(at)?;
        let segment = own
            .segments
            .iter()
            .find(|segment| segment.own.start <= offset && offset <= segment.own.end)?;
        Some(segment.run_text_start + offset - segment.own.start)
    }

    pub(super) fn cut<'a>(
        &self,
        at: usize,
        range: Range<usize>,
        insert: &'a str,
    ) -> Option<Cut<'a>> {
        let own = self.paragraphs.get(at)?;
        let segment = own
            .segments
            .iter()
            .find(|segment| segment.own.start <= range.start && range.end <= segment.own.end)?;
        let start = segment.run_text_start + range.start - segment.own.start;
        Some(Cut {
            range: start..start + range.len(),
            insert,
        })
    }

    pub(super) fn edited_texts(&self, cuts: &Cuts<'_>) -> Vec<String> {
        let cuts = cuts.0.as_slice();
        let text = self.run_text.text();
        let mut edited = String::new();
        self.paragraphs
            .iter()
            .map(|own| {
                let mut out = String::with_capacity(own.text.len());
                for segment in &own.segments {
                    let range = segment.run_text_start..segment.run_text_start + segment.own.len();
                    edited.clear();
                    let first = cuts.partition_point(|cut| cut.range.start < range.start);
                    let mut at = range.start;
                    for cut in cuts.get(first..).unwrap_or_default() {
                        if cut.range.start >= range.end {
                            break;
                        }
                        edited.push_str(text.get(at..cut.range.start).unwrap_or_default());
                        edited.push_str(cut.insert);
                        at = cut.range.end;
                    }
                    edited.push_str(text.get(at..range.end).unwrap_or_default());
                    if !edited.is_empty() {
                        if !out.is_empty() {
                            out.push('\n');
                        }
                        out.push_str(&edited);
                    }
                }
                out
            })
            .collect()
    }

    pub(super) fn write(
        &self,
        part: &[u8],
        cuts: &Cuts<'_>,
        sink: &mut impl Sink,
    ) -> Result<(), DocxEditError> {
        let pieces = self.run_text.pieces();
        let touched = piece_cuts(pieces, &cuts.0);
        let removed = self.removed_runs(part, &touched);
        let mut at = self.scope.start;
        let mut rest = touched.as_slice();
        while let Some(first) = rest.first() {
            let count = rest
                .iter()
                .take_while(|cut| cut.piece == first.piece)
                .count();
            let (own, after) = rest.split_at(count);
            rest = after;
            let Some(piece) = pieces.get(first.piece) else {
                continue;
            };
            if removed.get(first.piece).copied().unwrap_or_default() {
                if piece.run_bytes.start >= at {
                    sink.copy(at..piece.run_bytes.start)?;
                    at = piece.run_bytes.end;
                }
                continue;
            }
            let element = element(part, piece);
            sink.copy(at..element.start)?;
            self.write_piece(part, piece, own, sink)?;
            at = element.end;
        }
        sink.copy(at..self.scope.end)
    }

    fn removed_runs(&self, part: &[u8], touched: &[PieceCut<'_>]) -> Vec<bool> {
        let pieces = self.run_text.pieces();
        let mut gone = vec![false; pieces.len()];
        for (piece, cuts) in touched
            .chunk_by(|a, b| a.piece == b.piece)
            .filter_map(|cuts| Some((pieces.get(cuts.first()?.piece)?, cuts)))
        {
            let cut: usize = cuts.iter().map(|cut| cut.range.len()).sum();
            if cut == piece.text.len()
                && cuts.iter().all(|cut| cut.insert.is_none_or(str::is_empty))
                && let Some(slot) = cuts.first().and_then(|cut| gone.get_mut(cut.piece))
            {
                *slot = true;
            }
        }
        let mut at = 0;
        for run in pieces.chunk_by(|a, b| a.run_bytes == b.run_bytes) {
            let Some(flags) = gone.get_mut(at..at + run.len()) else {
                break;
            };
            at += run.len();
            let removed = flags.iter().all(|&gone| gone)
                && run
                    .first()
                    .is_some_and(|piece| removable(part, piece.run_bytes.clone()));
            if !removed {
                flags.fill(false);
            }
        }
        gone
    }

    fn write_piece(
        &self,
        part: &[u8],
        piece: &RunPiece,
        cuts: &[PieceCut<'_>],
        sink: &mut impl Sink,
    ) -> Result<(), DocxEditError> {
        let text = self.run_text.text();
        let mut atoms = Vec::new();
        let mut at = piece.text.start;
        for cut in cuts {
            push_text(
                &mut atoms,
                text.get(at..cut.range.start).unwrap_or_default(),
            );
            let mut insert = cut.insert.unwrap_or_default();
            while let Some(split) = insert.find(['\t', '\n']) {
                push_text(&mut atoms, insert.get(..split).unwrap_or_default());
                atoms.push(match insert.as_bytes().get(split) {
                    Some(b'\t') => Atom::Tab,
                    _ => Atom::Break,
                });
                insert = insert.get(split + 1..).unwrap_or_default();
            }
            push_text(&mut atoms, insert);
            at = cut.range.end;
        }
        push_text(&mut atoms, text.get(at..piece.text.end).unwrap_or_default());
        let prefix = prefix(part, piece.run_bytes.start);
        let (start_tag, end_tag): (Cow<'_, [u8]>, Cow<'_, [u8]>) = if is_symbol(part, piece) {
            (
                [b"<", prefix, b"t>"].concat().into(),
                [b"</", prefix, b"t>"].concat().into(),
            )
        } else {
            let element = element(part, piece);
            (
                part.get(element.start..piece.xml_bytes.start)
                    .unwrap_or_default()
                    .into(),
                part.get(piece.xml_bytes.end..element.end)
                    .unwrap_or_default()
                    .into(),
            )
        };
        for chunk in atoms.chunk_by(|a, b| matches!((a, b), (Atom::Text(_), Atom::Text(_)))) {
            match chunk.first() {
                Some(Atom::Tab) => sink.push(&[b"<", prefix, b"tab/>"].concat())?,
                Some(Atom::Break) => sink.push(&[b"<", prefix, b"br/>"].concat())?,
                Some(Atom::Text(_)) => {
                    let texts = chunk.iter().filter_map(|atom| match atom {
                        Atom::Text(text) => Some(*text),
                        Atom::Tab | Atom::Break => None,
                    });
                    let first = texts.clone().next().and_then(|text| text.chars().next());
                    let last = texts
                        .clone()
                        .next_back()
                        .and_then(|text| text.chars().next_back());
                    let spaced = [first, last]
                        .iter()
                        .flatten()
                        .any(|ch| XML_SPACE.contains(ch));
                    match spaced.then(|| with_preserve(&start_tag)).flatten() {
                        Some(tag) => sink.push(&tag)?,
                        None => sink.push(&start_tag)?,
                    }
                    for text in texts {
                        push_escaped(sink, text)?;
                    }
                    sink.push(&end_tag)?;
                }
                None => {}
            }
        }
        Ok(())
    }
}

impl OwnText {
    fn push(&mut self, run_text: &str, piece: &RunPiece) {
        let text = run_text.get(piece.text.clone()).unwrap_or_default();
        match self.segments.last_mut() {
            Some(last) if last.run_text_start + last.own.len() == piece.text.start => {
                last.own.end += text.len();
            }
            _ => {
                if !self.segments.is_empty() {
                    self.text.push('\n');
                }
                let start = self.text.len();
                self.segments.push(Segment {
                    own: start..start + text.len(),
                    run_text_start: piece.text.start,
                });
            }
        }
        self.text.push_str(text);
    }
}

fn piece_cuts<'a>(pieces: &[RunPiece], cuts: &[Cut<'a>]) -> Vec<PieceCut<'a>> {
    let mut touched = Vec::new();
    for cut in cuts {
        let first = pieces.partition_point(|piece| piece.text.end <= cut.range.start);
        for (at, piece) in pieces.iter().enumerate().skip(first) {
            if piece.text.start >= cut.range.end {
                break;
            }
            touched.push(PieceCut {
                piece: at,
                range: cut.range.start.max(piece.text.start)..cut.range.end.min(piece.text.end),
                insert: piece.text.contains(&cut.range.start).then_some(cut.insert),
            });
        }
    }
    touched
}

fn push_text<'a>(atoms: &mut Vec<Atom<'a>>, text: &'a str) {
    if !text.is_empty() {
        atoms.push(Atom::Text(text));
    }
}

/// `weavon_archive` keeps the kind of a [`RunPiece`] private. The doc of
/// `RunPiece::xml_bytes` in `weavon-archive/src/ooxml/run_text.rs` says that a
/// tab or a break piece is the whole element, and that a text piece is the
/// character data of a text element.
fn is_symbol(part: &[u8], piece: &RunPiece) -> bool {
    part.get(piece.xml_bytes.start) == Some(&b'<')
        && !matches!(part.get(piece.xml_bytes.start + 1), Some(b'!' | b'?'))
}

fn element(part: &[u8], piece: &RunPiece) -> Range<usize> {
    if is_symbol(part, piece) {
        return piece.xml_bytes.clone();
    }
    let before = part.get(..piece.xml_bytes.start).unwrap_or_default();
    let start = before
        .iter()
        .rposition(|&byte| byte == b'<')
        .unwrap_or(piece.xml_bytes.start);
    let after = part.get(piece.xml_bytes.end..).unwrap_or_default();
    let end = after
        .iter()
        .position(|&byte| byte == b'>')
        .map_or(piece.xml_bytes.end, |at| piece.xml_bytes.end + at + 1);
    start..end
}

fn prefix(part: &[u8], start: usize) -> &[u8] {
    let name = part.get(start + 1..).unwrap_or_default();
    let name_len = name
        .iter()
        .position(|&byte| xml_scan::is_space(byte) || matches!(byte, b'/' | b'>'))
        .unwrap_or(name.len());
    let name = name.get(..name_len).unwrap_or_default();
    name.iter()
        .position(|&byte| byte == b':')
        .and_then(|colon| name.get(..=colon))
        .unwrap_or_default()
}

fn with_preserve(tag: &[u8]) -> Option<Vec<u8>> {
    let body = tag.get(1..tag.len().saturating_sub(1))?;
    let body = std::str::from_utf8(body).ok()?;
    let (name, _) = xml_scan::split_name(body);
    let mut attributes = Attributes::new(body, name.len());
    while let Ok(Some(attribute)) = attributes.read() {
        if attribute.name != "xml:space" {
            continue;
        }
        if attribute.value == "preserve" {
            return None;
        }
        let after_name = attribute.at + attribute.name.len();
        let quote = body.get(after_name..)?.find(['"', '\''])?;
        let value = 1 + after_name + quote + 1;
        let end = value + attribute.value.len();
        return Some([tag.get(..value)?, b"preserve", tag.get(end..)?].concat());
    }
    let name_end = 1 + name.len();
    Some(
        [
            tag.get(..name_end)?,
            b" xml:space=\"preserve\"",
            tag.get(name_end..)?,
        ]
        .concat(),
    )
}

/// Writes `text` as character data. A CR is a reference, so a parser does
/// not change it into a LF (XML 1.0 section 2.11).
fn push_escaped(sink: &mut impl Sink, text: &str) -> Result<(), DocxEditError> {
    let mut data = String::new();
    for (at, line) in text.split('\r').enumerate() {
        if at > 0 {
            sink.push(b"&#13;")?;
        }
        let mut rest = line;
        while !rest.is_empty() {
            let mut end = rest.len().min(TEXT_BYTES_PER_PUSH);
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            let (chunk, after) = rest.split_at(end);
            data.clear();
            escape_xml_text(chunk, &mut data);
            sink.push(data.as_bytes())?;
            rest = after;
        }
    }
    Ok(())
}

fn removable(part: &[u8], run: Range<usize>) -> bool {
    let Some(bytes) = part.get(run) else {
        return false;
    };
    let Ok(source) = std::str::from_utf8(bytes) else {
        return false;
    };
    let mut scanner = Scanner::new(bytes);
    let mut depth = 0usize;
    let mut run_prefix = None;
    loop {
        let Ok(token) = scanner.read() else {
            return false;
        };
        let body = source.get(token.body).unwrap_or_default();
        match (token.kind, depth) {
            (Kind::Eof, _) => return depth == 0,
            (Kind::Start | Kind::Empty, _) => {
                let (name, _) = xml_scan::split_name(body);
                let (prefix, local) = name.split_once(':').unwrap_or(("", name));
                if depth == 0 {
                    run_prefix = Some(prefix);
                } else if depth == 1 {
                    let allowed = match local {
                        "rPr" | "t" | "tab" | "cr" => true,
                        "br" => text_wrapping(body, name.len()),
                        _ => false,
                    };
                    if !allowed || run_prefix != Some(prefix) {
                        return false;
                    }
                }
                if token.kind == Kind::Start {
                    depth += 1;
                }
            }
            (Kind::End, _) => depth = depth.saturating_sub(1),
            (Kind::Text, 1) if body.bytes().all(xml_scan::is_space) => {}
            (Kind::Text | Kind::Reference | Kind::CData | Kind::Comment | Kind::Pi, 1) => {
                return false;
            }
            _ => {}
        }
    }
}

fn text_wrapping(body: &str, name_len: usize) -> bool {
    let mut attributes = Attributes::new(body, name_len);
    while let Ok(Some(attribute)) = attributes.read() {
        let local = attribute.name.rsplit(':').next().unwrap_or_default();
        if local == "type" && attribute.value != "textWrapping" {
            return false;
        }
    }
    true
}

mod split;

pub(super) use split::{Markup, comment_end, comment_start};

#[cfg(test)]
mod tests;
