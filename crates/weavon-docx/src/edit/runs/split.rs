use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use weavon_archive::ooxml::RunPiece;
use weavon_archive::xml::escape_xml_text;
use weavon_core::shared::xml_scan::{self, Attributes, Kind, Scanner};

use super::super::attribution::Attribution;
use super::super::error::DocxEditError;
use super::super::index::{FreshIds, PackagePart};
use super::super::insert::push_text;
use super::super::output::Sink;
use super::super::scan::{PartTree, WordPrefix};
use super::{Cut, Cuts, Runs, XML_SPACE, element, is_symbol};

#[derive(Clone, Copy)]
pub(in crate::edit) enum Markup<'a> {
    Track(&'a Attribution),
    Comment { id: u32 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Keep,
    Delete(usize),
}

struct Head {
    start_tag: Range<usize>,
    props: Option<Props>,
    content_start: usize,
    end_tag_start: usize,
    prefix: String,
    word: WordPrefix,
}

struct Props {
    range: Range<usize>,
    change: Option<Change>,
}

struct Change {
    range: Range<usize>,
    id: Option<Range<usize>>,
}

struct Splice {
    at: Range<usize>,
    bytes: String,
}

impl Runs {
    pub(in crate::edit) fn write_marked(
        &self,
        part: &PackagePart,
        cuts: &Cuts<'_>,
        markup: Markup<'_>,
        ids: &mut FreshIds,
        sink: &mut impl Sink,
    ) -> Result<(), DocxEditError> {
        let cuts = cuts.0.as_slice();
        let pieces = self.run_text.pieces();
        let mut writer = Writer {
            part: &part.bytes,
            tree: &part.tree,
            cuts,
            markup,
            ids,
            inserted: vec![false; cuts.len()],
            written: 0,
            splices: Vec::new(),
        };
        for (run, own) in touched_runs(pieces, cuts) {
            let own: Vec<&RunPiece> = own
                .iter()
                .filter_map(|&at| pieces.get(at))
                .filter(|piece| !piece.text.is_empty())
                .collect();
            writer.run(run, &own, self.run_text.text(), sink)?;
        }
        let mut splices = writer.splices;
        splices.sort_by_key(|splice| splice.at.start);
        let mut at = self.scope.start;
        for splice in splices {
            sink.copy(at..splice.at.start)?;
            sink.push(splice.bytes.as_bytes())?;
            at = splice.at.end;
        }
        sink.copy(at..self.scope.end)
    }
}

fn touched_runs(pieces: &[RunPiece], cuts: &[Cut<'_>]) -> Vec<(Range<usize>, Vec<usize>)> {
    let mut starts = BTreeSet::new();
    for cut in cuts {
        let first = pieces.partition_point(|piece| piece.text.end <= cut.range.start);
        for piece in pieces.get(first..).unwrap_or_default() {
            if piece.text.start >= cut.range.end {
                break;
            }
            starts.insert(piece.run_bytes.start);
        }
    }
    let mut runs: BTreeMap<usize, (Range<usize>, Vec<usize>)> = BTreeMap::new();
    for (at, piece) in pieces.iter().enumerate() {
        if starts.contains(&piece.run_bytes.start) {
            runs.entry(piece.run_bytes.start)
                .or_insert_with(|| (piece.run_bytes.clone(), Vec::new()))
                .1
                .push(at);
        }
    }
    runs.into_values().collect()
}

struct Writer<'w, 'c> {
    part: &'w [u8],
    tree: &'w PartTree,
    cuts: &'w [Cut<'c>],
    markup: Markup<'w>,
    ids: &'w mut FreshIds,
    inserted: Vec<bool>,
    written: usize,
    splices: Vec<Splice>,
}

struct RunState<'h> {
    head: &'h Head,
    open: Option<Class>,
    out: String,
}

impl Writer<'_, '_> {
    fn run(
        &mut self,
        run: Range<usize>,
        own: &[&RunPiece],
        text: &str,
        sink: &impl Sink,
    ) -> Result<(), DocxEditError> {
        let (Some(first), Some(last)) = (own.first(), own.last()) else {
            return Ok(());
        };
        let head = head(self.part, self.tree, run.clone()).ok_or_else(|| {
            DocxEditError::verify(None, "a run with text has no start tag and end tag")
        })?;
        let leading_blank = self.blank(head.content_start..element(self.part, first).start);
        let trailing_blank = self.blank(element(self.part, last).end..head.end_tag_start);
        let pieces: Vec<Vec<(Range<usize>, Option<usize>)>> = own
            .iter()
            .map(|piece| self.subs(piece.text.clone()))
            .collect();
        let first_sub = pieces.first().and_then(|subs| subs.first());
        let mut state = RunState {
            head: &head,
            open: None,
            out: String::new(),
        };
        let early_mark = leading_blank && first_sub.is_some_and(|sub| self.starts_comment(sub));
        if early_mark {
            self.push_comment_start(&mut state);
        }
        let initial = match first_sub {
            Some(sub) if leading_blank => self.class(sub.1),
            _ => Class::Keep,
        };
        if let Class::Delete(_) = initial {
            self.push_del_start(&mut state, sink)?;
        }
        state.open = Some(initial);
        self.splice(run.start..run.start, &mut state, sink)?;
        for (at, (piece, subs)) in own.iter().zip(&pieces).enumerate() {
            let place = element(self.part, piece);
            let is_last = at + 1 == own.len();
            for (number, sub) in subs.iter().enumerate() {
                if self.starts_comment(sub) && !(early_mark && at == 0 && number == 0) {
                    self.close(&mut state, sink)?;
                    self.push_comment_start(&mut state);
                }
                let class = self.class(sub.1);
                if state.open != Some(class) {
                    self.close(&mut state, sink)?;
                    self.open(&mut state, class, sink)?;
                }
                self.push_sub(&mut state, piece, &place, &sub.0, text);
                if self.ends_comment(sub)
                    && !(is_last && number + 1 == subs.len() && trailing_blank)
                {
                    self.close(&mut state, sink)?;
                    self.push_comment_end(&mut state);
                }
                self.check(&state, sink)?;
            }
            let gap_end = match own.get(at + 1) {
                Some(next) => element(self.part, next).start,
                None => head.end_tag_start,
            };
            self.keep_non_text(&mut state, place.end..gap_end, sink)?;
            if self.part.get(place.clone()) != Some(state.out.as_bytes()) {
                self.splice(place, &mut state, sink)?;
            } else {
                state.out.clear();
            }
        }
        if let Some(Class::Delete(cut)) = state.open {
            state.out.push_str(&format!("</{}del>", head.word.prefix));
            self.push_insert(&mut state, cut)?;
        }
        let ends_at_run_end = pieces
            .last()
            .and_then(|subs| subs.last())
            .is_some_and(|sub| self.ends_comment(sub));
        if ends_at_run_end && trailing_blank {
            self.push_comment_end(&mut state);
        }
        self.splice(run.end..run.end, &mut state, sink)
    }

    fn keep_non_text(
        &mut self,
        state: &mut RunState<'_>,
        gap: Range<usize>,
        sink: &impl Sink,
    ) -> Result<(), DocxEditError> {
        if self.blank(gap) || state.open == Some(Class::Keep) {
            return Ok(());
        }
        self.close(state, sink)?;
        self.open(state, Class::Keep, sink)
    }

    fn blank(&self, range: Range<usize>) -> bool {
        self.part
            .get(range)
            .is_some_and(|bytes| bytes.iter().all(|&byte| xml_scan::is_space(byte)))
    }

    fn comment_cut(&self, sub: &(Range<usize>, Option<usize>)) -> Option<&Cut<'_>> {
        match self.markup {
            Markup::Comment { .. } => sub.1.and_then(|cut| self.cuts.get(cut)),
            Markup::Track(_) => None,
        }
    }

    fn starts_comment(&self, sub: &(Range<usize>, Option<usize>)) -> bool {
        self.comment_cut(sub)
            .is_some_and(|cut| cut.range.start == sub.0.start)
    }

    fn ends_comment(&self, sub: &(Range<usize>, Option<usize>)) -> bool {
        self.comment_cut(sub)
            .is_some_and(|cut| cut.range.end == sub.0.end)
    }

    fn class(&self, cut: Option<usize>) -> Class {
        match (self.markup, cut) {
            (Markup::Track(_), Some(cut)) => Class::Delete(cut),
            _ => Class::Keep,
        }
    }

    fn subs(&self, text: Range<usize>) -> Vec<(Range<usize>, Option<usize>)> {
        let mut subs = Vec::new();
        let mut at = text.start;
        let first = self.cuts.partition_point(|cut| cut.range.end <= text.start);
        for (number, cut) in self.cuts.iter().enumerate().skip(first) {
            if cut.range.start >= text.end {
                break;
            }
            let start = cut.range.start.max(text.start);
            let end = cut.range.end.min(text.end);
            if start > at {
                subs.push((at..start, None));
            }
            subs.push((start..end, Some(number)));
            at = end;
        }
        if at < text.end {
            subs.push((at..text.end, None));
        }
        subs
    }

    fn splice(
        &mut self,
        at: Range<usize>,
        state: &mut RunState<'_>,
        sink: &impl Sink,
    ) -> Result<(), DocxEditError> {
        self.check(state, sink)?;
        if !(at.is_empty() && state.out.is_empty()) {
            self.written += state.out.len();
            self.splices.push(Splice {
                at,
                bytes: std::mem::take(&mut state.out),
            });
        }
        Ok(())
    }

    fn check(&self, state: &RunState<'_>, sink: &impl Sink) -> Result<(), DocxEditError> {
        sink.check_fits(self.written.saturating_add(state.out.len()))
    }

    fn close(&mut self, state: &mut RunState<'_>, sink: &impl Sink) -> Result<(), DocxEditError> {
        let prefix = &state.head.prefix;
        match state.open.take() {
            Some(Class::Keep) => state.out.push_str(&format!("</{prefix}r>")),
            Some(Class::Delete(cut)) => {
                state
                    .out
                    .push_str(&format!("</{prefix}r></{}del>", state.head.word.prefix));
                self.push_insert(state, cut)?;
            }
            None => {}
        }
        self.check(state, sink)
    }

    fn open(
        &mut self,
        state: &mut RunState<'_>,
        class: Class,
        sink: &impl Sink,
    ) -> Result<(), DocxEditError> {
        if let Class::Delete(_) = class {
            self.push_del_start(state, sink)?;
        }
        let head = state.head;
        state.out.push_str(self.text(head.start_tag.clone()));
        if let Some(props) = &head.props {
            match props.change.as_ref().and_then(|change| change.id.as_ref()) {
                Some(id) => {
                    state.out.push_str(self.text(props.range.start..id.start));
                    state.out.push_str(&self.ids.take()?.to_string());
                    state.out.push_str(self.text(id.end..props.range.end));
                }
                None => state.out.push_str(self.text(props.range.clone())),
            }
        }
        state.open = Some(class);
        self.check(state, sink)
    }

    fn push_del_start(
        &mut self,
        state: &mut RunState<'_>,
        sink: &impl Sink,
    ) -> Result<(), DocxEditError> {
        if let Markup::Track(by) = self.markup {
            let word = &state.head.word;
            state.out.push_str(&format!("<{}del", word.prefix));
            by.push_attributes(word, self.ids.take()?, &mut state.out);
            state.out.push('>');
        }
        self.check(state, sink)
    }

    fn push_insert(&mut self, state: &mut RunState<'_>, cut: usize) -> Result<(), DocxEditError> {
        let (Markup::Track(by), Some(done), Some(cut)) =
            (self.markup, self.inserted.get_mut(cut), self.cuts.get(cut))
        else {
            return Ok(());
        };
        if std::mem::replace(done, true) || cut.insert.is_empty() {
            return Ok(());
        }
        let id = self.ids.take()?;
        let head = state.head;
        let prefix = &head.prefix;
        state.out.push_str(&format!("<{}ins", head.word.prefix));
        by.push_attributes(&head.word, id, &mut state.out);
        state.out.push('>');
        state.out.push_str(self.text(head.start_tag.clone()));
        if let Some(props) = &head.props {
            match &props.change {
                Some(Change { range: change, .. }) => {
                    state
                        .out
                        .push_str(self.text(props.range.start..change.start));
                    state.out.push_str(self.text(change.end..props.range.end));
                }
                None => state.out.push_str(self.text(props.range.clone())),
            }
        }
        push_text(prefix, cut.insert, &mut state.out);
        state
            .out
            .push_str(&format!("</{prefix}r></{}ins>", head.word.prefix));
        Ok(())
    }

    fn push_comment_start(&self, state: &mut RunState<'_>) {
        if let Markup::Comment { id } = self.markup {
            state.out.push_str(&comment_start(&state.head.word, id));
        }
    }

    fn push_comment_end(&self, state: &mut RunState<'_>) {
        if let Markup::Comment { id } = self.markup {
            state.out.push_str(&comment_end(&state.head.word, id));
        }
    }

    fn push_sub(
        &self,
        state: &mut RunState<'_>,
        piece: &RunPiece,
        place: &Range<usize>,
        sub: &Range<usize>,
        text: &str,
    ) {
        let whole = *sub == piece.text;
        if is_symbol(self.part, piece) || (whole && state.open == Some(Class::Keep)) {
            state.out.push_str(self.text(place.clone()));
            return;
        }
        let prefix = &state.head.prefix;
        let name = match state.open {
            Some(Class::Delete(_)) => "delText",
            _ => "t",
        };
        let text = text.get(sub.clone()).unwrap_or_default();
        let spaced = [text.chars().next(), text.chars().next_back()]
            .iter()
            .flatten()
            .any(|ch| XML_SPACE.contains(ch));
        let space = if spaced {
            " xml:space=\"preserve\""
        } else {
            ""
        };
        state.out.push_str(&format!("<{prefix}{name}{space}>"));
        for (at, line) in text.split('\r').enumerate() {
            if at > 0 {
                state.out.push_str("&#13;");
            }
            escape_xml_text(line, &mut state.out);
        }
        state.out.push_str(&format!("</{prefix}{name}>"));
    }

    fn text(&self, range: Range<usize>) -> &str {
        self.part
            .get(range)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .unwrap_or_default()
    }
}

pub(in crate::edit) fn comment_start(word: &WordPrefix, id: u32) -> String {
    let WordPrefix {
        prefix,
        declaration,
    } = word;
    format!(r#"<{prefix}commentRangeStart{declaration} {prefix}id="{id}"/>"#)
}

pub(in crate::edit) fn comment_end(word: &WordPrefix, id: u32) -> String {
    let WordPrefix {
        prefix,
        declaration,
    } = word;
    format!(
        r#"<{prefix}commentRangeEnd{declaration} {prefix}id="{id}"/><{prefix}r{declaration}><{prefix}commentReference {prefix}id="{id}"/></{prefix}r>"#
    )
}

fn head(part: &[u8], tree: &PartTree, run: Range<usize>) -> Option<Head> {
    let bytes = part.get(run.clone())?;
    let source = std::str::from_utf8(bytes).ok()?;
    let mut scanner = Scanner::new(bytes);
    let token = scanner.read().ok()?;
    if token.kind != Kind::Start {
        return None;
    }
    let (name, _) = xml_scan::split_name(source.get(token.body)?);
    let prefix = name.rsplit_once(':').map_or("", |(prefix, _)| prefix);
    let prefix = if prefix.is_empty() {
        String::new()
    } else {
        format!("{prefix}:")
    };
    let start_tag = run.start..run.start + scanner.position();
    let (props, content_start) = loop {
        let at = scanner.position();
        let token = scanner.read().ok()?;
        let body = source.get(token.body.clone())?;
        match token.kind {
            Kind::Text if body.bytes().all(xml_scan::is_space) => {}
            Kind::Comment | Kind::Pi => {}
            Kind::Start | Kind::Empty if local(xml_scan::split_name(body).0) == "rPr" => {
                let range = if token.kind == Kind::Empty {
                    at..scanner.position()
                } else {
                    at..skip_open_element(&mut scanner)?
                };
                let shift = |range: Range<usize>| run.start + range.start..run.start + range.end;
                let props = Props {
                    range: shift(range.clone()),
                    change: change(source, range.clone()).map(|change| Change {
                        range: shift(change.range),
                        id: change.id.map(shift),
                    }),
                };
                break (Some(props), run.start + range.end);
            }
            _ => break (None, run.start + at),
        }
    };
    let end_tag_start = run.start + bytes.iter().rposition(|&byte| byte == b'<')?;
    Some(Head {
        start_tag,
        props,
        content_start,
        end_tag_start,
        word: tree.word_prefix(run.start, &prefix),
        prefix,
    })
}

fn skip_open_element(scanner: &mut Scanner<'_>) -> Option<usize> {
    let mut depth = 1usize;
    while depth > 0 {
        match scanner.read().ok()?.kind {
            Kind::Start => depth += 1,
            Kind::End => depth -= 1,
            Kind::Eof => return None,
            _ => {}
        }
    }
    Some(scanner.position())
}

fn change(source: &str, props: Range<usize>) -> Option<Change> {
    let base = props.start;
    let bytes = source.as_bytes().get(props)?;
    let mut scanner = Scanner::new(bytes);
    let mut depth = 0usize;
    let mut found: Option<(usize, Option<Range<usize>>)> = None;
    loop {
        let at = base + scanner.position();
        let token = scanner.read().ok()?;
        let body = source
            .get(base + token.body.start..base + token.body.end)
            .unwrap_or_default();
        match token.kind {
            Kind::Eof => return None,
            Kind::Start | Kind::Empty => {
                let (name, _) = xml_scan::split_name(body);
                if depth == 1 && found.is_none() && local(name) == "rPrChange" {
                    let shift = base + token.body.start;
                    let id = id_value(body, name.len())
                        .map(|value| shift + value.start..shift + value.end);
                    if token.kind == Kind::Empty {
                        let range = at..base + scanner.position();
                        return Some(Change { range, id });
                    }
                    found = Some((at, id));
                }
                if token.kind == Kind::Start {
                    depth += 1;
                }
            }
            Kind::End => {
                depth = depth.saturating_sub(1);
                if depth == 1
                    && let Some((start, id)) = found
                {
                    let range = start..base + scanner.position();
                    return Some(Change { range, id });
                }
            }
            _ => {}
        }
    }
}

fn id_value(body: &str, name_len: usize) -> Option<Range<usize>> {
    let mut attributes = Attributes::new(body, name_len);
    while let Ok(Some(attribute)) = attributes.read() {
        if attribute.name.contains(':') && local(attribute.name) == "id" {
            let after_name = attribute.at + attribute.name.len();
            let quote = body.get(after_name..)?.find(['"', '\''])?;
            let start = after_name + quote + 1;
            return Some(start..start + attribute.value.len());
        }
    }
    None
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}
