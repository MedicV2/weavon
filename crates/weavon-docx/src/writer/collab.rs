//! Collaboration markup (ADR 34 items 7 and 12): tracked changes, comment
//! spans and callout boxes.
//!
//! Compat mode writes each `insertion` or `deletion` span as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->
//! does: one `w:ins` or `w:del` element around the span content, a `w:id`
//! count for each kind that starts at 1, and the `date` pair as it is.
//!
//! Native mode and the `x_criticmarkup` extension write tracked changes on
//! each run, on paragraph marks and on `insertion` and `deletion` divs. They
//! also check each `date` pair, put the adjacent runs of one change in one
//! element, and turn a `comment` span into a Word comment (with a preceding
//! `mark` span as the comment range). Callout boxes need native mode.

use std::collections::HashSet;
use std::fmt::Write;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText;

use crate::Result;
use weavon_ast::callout::{Callout, CalloutKind};
use weavon_ast::diff::{DELETION_CLASS, INSERTION_CLASS};
use weavon_ast::{Attr, Block, Inline};
use weavon_core::Diagnostic;

use super::Renderer;
use super::blocks::Flow;
use super::inlines::Run;
use super::xml::{Xml, bookmark_end};

/// The author of a tracked change with no `author` pair, as in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
const DEFAULT_AUTHOR: &str = "unknown";

/// The changes that make the runs of a deletion deleted text, as Word
/// requires.
const DELETED_TEXT: &[(&str, &str)] = &[
    ("<w:t>", "<w:delText>"),
    ("<w:t ", "<w:delText "),
    ("</w:t>", "</w:delText>"),
    ("<w:instrText", "<w:delInstrText"),
    ("</w:instrText>", "</w:delInstrText>"),
];

/// The kind of a tracked change.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ChangeKind {
    Insertion,
    Deletion,
}

impl ChangeKind {
    fn of(attr: &Attr) -> Option<Self> {
        if attr.has_class(INSERTION_CLASS) {
            Some(Self::Insertion)
        } else if attr.has_class(DELETION_CLASS) {
            Some(Self::Deletion)
        } else {
            None
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Self::Insertion => "w:ins",
            Self::Deletion => "w:del",
        }
    }
}

/// A tracked change that is in effect for the runs that the writer writes.
pub(super) struct Change {
    kind: ChangeKind,
    author: String,
    date: Option<String>,
    /// The number of the span or div of the change, from
    /// [`Collab::serial`].
    serial: u64,
}

impl Renderer<'_> {
    /// Returns the change of an `insertion` or `deletion` span or div, when
    /// native tracked changes are on.
    fn change_for(&mut self, attr: &Attr) -> Option<Change> {
        if !self.collab.tracking {
            return None;
        }
        let kind = ChangeKind::of(attr)?;
        let date = if attr.get("date").is_some() {
            self.date_of(attr)
        } else {
            self.collab.date.clone()
        };
        self.collab.serial += 1;
        Some(Change {
            kind,
            author: attr.get("author").unwrap_or(DEFAULT_AUTHOR).to_owned(),
            date,
            serial: self.collab.serial,
        })
    }

    /// Returns the `w:date` value for the `date` pair of a change or a
    /// comment. With native tracked changes, the value must be an
    /// `xsd:dateTime` or a date. A date gets the time `T00:00:00Z`. For
    /// another value, the result is `None` and the context gets a warning.
    /// Compat mode keeps the value as it is, as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does.
    pub(super) fn date_of(&mut self, attr: &Attr) -> Option<String> {
        let date = attr.get("date")?;
        if !self.collab.tracking {
            return Some(date.to_owned());
        }
        let checked = xsd_date_time(date);
        if checked.is_none() && self.collab.invalid_dates.insert(date.to_owned()) {
            self.context.emit_diagnostic(
                Diagnostic::warning(
                    "W_DOCX_INVALID_DATE",
                    format!(
                        "The date \"{date}\" is not an ISO 8601 date or date and time. \
                         The DOCX output has no date for this change or comment."
                    ),
                )
                .with_help("Use a value such as 2026-11-30 or 2026-11-30T12:00:00Z."),
            );
        }
        checked
    }

    /// Returns the `w:author` value of a comment. A comment with no `author`
    /// pair gets the author `unknown` with native tracked changes, because
    /// OOXML requires the attribute. Compat mode omits it, as Pandoc 3.14
    /// does.
    pub(super) fn comment_author<'a>(&self, attr: &'a Attr) -> Option<&'a str> {
        attr.get("author")
            .or_else(|| self.collab.tracking.then_some(DEFAULT_AUTHOR))
    }

    /// Writes the attributes of a change element: the next ID, the author
    /// and the date.
    fn change_attributes(&mut self, out: &mut Xml, author: &str, date: Option<&str>) -> u64 {
        let id = self.word_id();
        write_change_attributes(out, id, author, date);
        id
    }

    /// Returns `true` when a tracked change is in effect.
    pub(super) fn has_change(&self) -> bool {
        self.collab.change.is_some()
    }

    /// Writes runs in the element of the change in effect, if any. A
    /// deletion gets `w:delText` in place of `w:t`, as Word requires.
    pub(super) fn tracked(
        &mut self,
        out: &mut Xml,
        write: impl FnOnce(&mut Self, &mut Xml) -> Result<()>,
    ) -> Result<()> {
        let mut write = Some(write);
        self.tracked_dyn(out, &mut |this, out| {
            write.take().map_or(Ok(()), |f| f(this, out))
        })
    }

    #[inline(never)]
    fn tracked_dyn(
        &mut self,
        out: &mut Xml,
        write: &mut dyn FnMut(&mut Self, &mut Xml) -> Result<()>,
    ) -> Result<()> {
        let Some(change) = self.collab.change.take() else {
            return write(self, out);
        };
        let tag = change.kind.tag();
        let close = match change.kind {
            ChangeKind::Insertion => "</w:ins>",
            ChangeKind::Deletion => "</w:del>",
        };
        // The runs of one change that follow each other go in one element,
        // so that Word shows one revision and a reader gets one span.
        let place = (std::ptr::from_ref::<Xml>(out).addr(), change.serial);
        if self.collab.last_close == Some((place.0, out.len(), place.1)) && out.ends_with(close) {
            out.truncate_suffix(close);
        } else {
            let _ = write!(out, "<{tag}");
            self.change_attributes(out, &change.author, change.date.as_deref());
            out.raw(">");
        }
        let start = out.len();
        let result = write(self, out);
        if change.kind == ChangeKind::Deletion {
            out.replace_from(start, DELETED_TEXT)?;
        }
        out.raw(close);
        self.collab.last_close = Some((place.0, out.len(), place.1));
        self.collab.change = Some(change);
        result
    }

    /// Runs `write` with no change in effect, for content in another part,
    /// such as a comment.
    pub(super) fn untracked<T>(&mut self, write: impl FnOnce(&mut Self) -> T) -> T {
        let change = self.collab.change.take();
        let result = write(self);
        self.collab.change = change;
        result
    }

    /// Writes the paragraph mark change, `<w:rPr><w:ins … /></w:rPr>`, at
    /// the end of `w:pPr` when a change is in effect.
    pub(super) fn paragraph_mark_change(&mut self, out: &mut Xml) {
        let Some(change) = self.collab.change.take() else {
            return;
        };
        let _ = write!(out, "<w:rPr><{}", change.kind.tag());
        self.change_attributes(out, &change.author, change.date.as_deref());
        out.raw(" /></w:rPr>");
        self.collab.change = Some(change);
    }

    /// Writes an `insertion` or `deletion` span as a tracked change.
    /// Returns `false`, and writes nothing, for another span.
    pub(super) fn tracked_span(
        &mut self,
        out: &mut Xml,
        attr: &Attr,
        children: &[Inline],
        run: Run<'_>,
        depth: usize,
    ) -> Result<bool> {
        if !self.collab.tracking {
            return self.pandoc_tracked_span(out, attr, children, run, depth);
        }
        let Some(previous) = self.enter_change(Some(attr)) else {
            return Ok(false);
        };
        let result = self.plain_span(out, attr, children, run, depth);
        self.leave_change(Some(previous));
        result.map(|()| true)
    }

    /// Writes an `insertion` or `deletion` span as Pandoc 3.14 does: the
    /// span bookmark around one `w:ins` or `w:del` element with the span
    /// content. The text of a deletion and of its notes becomes
    /// `w:delText`. Returns `false`, and writes nothing, for another span.
    fn pandoc_tracked_span(
        &mut self,
        out: &mut Xml,
        attr: &Attr,
        children: &[Inline],
        run: Run<'_>,
        depth: usize,
    ) -> Result<bool> {
        let Some(kind) = ChangeKind::of(attr) else {
            return Ok(false);
        };
        let id = self.collab.next_span_id(kind);
        let date = self.date_of(attr);
        let bookmark = self.bookmark(out, &attr.id);
        let tag = kind.tag();
        let _ = write!(out, "<{tag}");
        write_change_attributes(
            out,
            id,
            attr.get("author").unwrap_or(DEFAULT_AUTHOR),
            date.as_deref(),
        );
        out.raw(">");
        let start = out.len();
        let notes = self.notes.len();
        self.span_content(out, attr, children, run, depth)?;
        if kind == ChangeKind::Deletion {
            out.replace_from(start, DELETED_TEXT)?;
            self.notes.replace_from(notes, DELETED_TEXT)?;
        }
        out.close_element(tag, start)?;
        bookmark_end(out, bookmark);
        Ok(true)
    }

    /// Writes the blocks of an `insertion` or `deletion` div as a tracked
    /// change: each paragraph mark and each run gets the change. Returns
    /// `false`, and writes nothing, for another div.
    pub(super) fn tracked_div(
        &mut self,
        out: &mut Xml,
        attr: &Attr,
        blocks: &[Block],
        flow: Flow<'_>,
        depth: usize,
    ) -> Result<bool> {
        let Some(previous) = self.enter_change(Some(attr)) else {
            return Ok(false);
        };
        let result = self.plain_div(out, attr, blocks, flow, depth);
        self.leave_change(Some(previous));
        result.map(|()| true)
    }

    /// Returns the blocks of a list item. With tracked changes on, the blocks
    /// of an `insertion` or `deletion` div take its place, each with the div,
    /// so that an added or removed item keeps its list number.
    pub(super) fn item_blocks<'b>(&self, item: &'b [Block]) -> Vec<(Option<&'b Attr>, &'b Block)> {
        let mut out = Vec::with_capacity(item.len());
        for block in item {
            match block {
                Block::Div(b) if self.collab.tracking && ChangeKind::of(&b.0).is_some() => {
                    let (attr, blocks) = &**b;
                    out.extend(blocks.iter().map(|block| (Some(attr), block)));
                }
                _ => out.push((None, block)),
            }
        }
        out
    }

    /// Puts the change of the div `attr` in effect, if any. Returns the
    /// change to restore with [`Renderer::leave_change`].
    pub(super) fn enter_change(&mut self, attr: Option<&Attr>) -> Option<Option<Change>> {
        let change = self.change_for(attr?)?;
        Some(self.collab.change.replace(change))
    }

    /// Restores the change that [`Renderer::enter_change`] returned.
    pub(super) fn leave_change(&mut self, previous: Option<Option<Change>>) {
        if let Some(previous) = previous {
            self.collab.change = previous;
        }
    }

    /// Writes a `comment` span: an empty comment range at this point and the
    /// span content as the comment text in `word/comments.xml`. Returns
    /// `false`, and writes nothing, when neither native mode nor
    /// `x_criticmarkup` is active or the span has no `comment` class. Without
    /// native mode or `x_criticmarkup`, the span text stays in the body, as in
    /// Pandoc 3.14.
    pub(super) fn comment_span(
        &mut self,
        out: &mut Xml,
        attr: &Attr,
        children: &[Inline],
        run: Run<'_>,
        depth: usize,
    ) -> Result<bool> {
        if !self.collab.comment_spans || !attr.has_class("comment") {
            return Ok(false);
        }
        let id = self.word_id();
        self.comment_text(id, attr, children, depth)?;
        let _ = write!(
            out,
            "<w:commentRangeStart w:id=\"{id}\" /><w:commentRangeEnd w:id=\"{id}\" />"
        );
        self.comment_reference(out, id, run);
        Ok(true)
    }

    /// Writes a CriticMarkup highlight with a comment, `{==text==}{>>note<<}`:
    /// a `mark` span directly before a `comment` span. The comment range is
    /// the highlighted text, and the text keeps its highlight. Returns
    /// `false`, and writes nothing, when neither native mode nor
    /// `x_criticmarkup` is active or the spans are of other kinds.
    pub(super) fn ranged_comment(
        &mut self,
        out: &mut Xml,
        mark: &(Attr, Vec<Inline>),
        note: &(Attr, Vec<Inline>),
        run: Run<'_>,
        depth: usize,
    ) -> Result<bool> {
        if !self.collab.comment_spans || !mark.0.has_class("mark") || !note.0.has_class("comment") {
            return Ok(false);
        }
        let id = self.word_id();
        self.comment_text(id, &note.0, &note.1, depth)?;
        let _ = write!(out, "<w:commentRangeStart w:id=\"{id}\" />");
        self.span(out, &mark.0, &mark.1, run, depth)?;
        let _ = write!(out, "<w:commentRangeEnd w:id=\"{id}\" />");
        self.comment_reference(out, id, run);
        Ok(true)
    }

    /// Writes a callout `Div` as a table with one shaded cell, a colored
    /// left border and a bold title. Returns `false`, and writes nothing,
    /// outside native mode or for a div that is not a callout.
    pub(super) fn callout(
        &mut self,
        out: &mut Xml,
        attr: &Attr,
        blocks: &[Block],
        flow: Flow<'_>,
        depth: usize,
    ) -> Result<bool> {
        if !self.collab.native {
            return Ok(false);
        }
        let Some(callout) = Callout::from_block(&Block::div(attr.clone(), Vec::new())) else {
            return Ok(false);
        };
        let (accent, fill) = colors(&callout.kind);
        let bookmark = self.block_bookmark(out, &attr.id);
        let mut table = out.fragment();
        table.element();
        let _ = write!(
            table,
            concat!(
                r#"<w:tbl><w:tblPr><w:tblW w:w="5000" w:type="pct" />"#,
                r#"<w:tblBorders><w:left w:val="single" w:sz="18" w:space="0" w:color="{accent}" /></w:tblBorders>"#,
                r#"<w:shd w:val="clear" w:color="auto" w:fill="{fill}" />"#,
                r#"<w:tblCellMar><w:top w:w="80" w:type="dxa" /><w:left w:w="160" w:type="dxa" />"#,
                r#"<w:bottom w:w="80" w:type="dxa" /><w:right w:w="160" w:type="dxa" /></w:tblCellMar>"#,
                r#"<w:tblLook w:firstRow="0" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="1" w:noVBand="1" w:val="0000" />"#,
                r#"</w:tblPr><w:tblGrid><w:gridCol w:w="7920" /></w:tblGrid><w:tr><w:tc><w:tcPr>"#,
                r#"<w:tcW w:w="5000" w:type="pct" /><w:shd w:val="clear" w:color="auto" w:fill="{fill}" />"#,
                r#"</w:tcPr>"#,
            ),
            accent = accent,
            fill = fill,
        );
        let mut cell = table.fragment();
        let mut title_flow = Flow {
            list: None,
            level: 0,
            ..flow
        };
        self.open_paragraph(&mut cell, &mut title_flow, Some("Compact"));
        let title = callout
            .title
            .clone()
            .unwrap_or_else(|| callout.kind.title().into_text());
        let title_run = title_flow.run.strong();
        self.tracked(&mut cell, |_, cell| {
            title_run.text(cell, &title);
            Ok(())
        })?;
        cell.raw("</w:p>");
        self.first = true;
        self.blocks(
            &mut cell,
            blocks,
            Flow {
                list: None,
                level: 0,
                run: flow.run.with_attr(attr),
                ..flow
            },
            depth + 1,
        )?;
        if cell.ends_with("</w:tbl>") {
            cell.raw("<w:p />");
        }
        table.append(cell);
        table.raw("</w:tc></w:tr></w:tbl>");
        out.append(table);
        super::xml::block_bookmark_end(out, bookmark);
        self.first = true;
        Ok(true)
    }
}

/// The settings and the state of the collaboration features.
pub(super) struct Collab {
    /// Native mode: callouts and table styles from the metadata.
    native: bool,
    /// Native mode or `x_criticmarkup`: tracked changes on runs, paragraph
    /// marks and divs, new comment IDs and checked dates.
    pub(super) tracking: bool,
    /// Native mode or `x_criticmarkup`: a `comment` span becomes a Word comment.
    comment_spans: bool,
    /// The date of a change with no `date` pair: the `SOURCE_DATE_EPOCH`
    /// time, when set.
    date: Option<String>,
    /// The table style of a table with no `custom-style` pair: the metadata
    /// field `default-table-style`, in native mode.
    pub(super) table_style: Option<String>,
    /// The change in effect.
    change: Option<Change>,
    /// The last `w:id` of a compat insertion span and deletion span.
    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> counts each kind from 1, apart from the other IDs.
    span_ids: (u64, u64),
    /// The invalid `date` values that already have a warning.
    invalid_dates: HashSet<String>,
    /// The number of the last change span or div.
    serial: u64,
    /// The buffer address, the buffer length and the change serial at the
    /// end of the last change element. A run of the same change at that
    /// place goes into the same element.
    last_close: Option<(usize, usize, u64)>,
}

impl Collab {
    pub(super) fn new(
        native: bool,
        tracking: bool,
        comment_spans: bool,
        date: Option<String>,
        table_style: Option<String>,
    ) -> Self {
        Self {
            native,
            tracking,
            comment_spans,
            date,
            table_style,
            change: None,
            span_ids: (0, 0),
            invalid_dates: HashSet::new(),
            serial: 0,
            last_close: None,
        }
    }

    /// Returns the next `w:id` of a compat span of the change `kind`.
    fn next_span_id(&mut self, kind: ChangeKind) -> u64 {
        let last = match kind {
            ChangeKind::Insertion => &mut self.span_ids.0,
            ChangeKind::Deletion => &mut self.span_ids.1,
        };
        *last += 1;
        *last
    }
}

/// Writes the attributes of a change element: `w:id`, `w:author` and the
/// optional `w:date`.
fn write_change_attributes(out: &mut Xml, id: u64, author: &str, date: Option<&str>) {
    let _ = write!(out, " w:id=\"{id}\" w:author=\"");
    out.escaped(author);
    out.raw("\"");
    if let Some(date) = date {
        out.raw(" w:date=\"");
        out.escaped(date);
        out.raw("\"");
    }
}

/// Returns `value` as an `xsd:dateTime` value, or `None` when it is not a
/// valid date and time. The accepted forms are `YYYY-MM-DD`, which gets the
/// time `T00:00:00Z`, and `YYYY-MM-DDTHH:MM:SS` with optional decimal
/// seconds and an optional zone `Z` or `+HH:MM` or `-HH:MM`. For example,
/// `2026-11-30` gives `2026-11-30T00:00:00Z`, and `yesterday` gives `None`.
fn xsd_date_time(value: &str) -> Option<String> {
    let (date, time) = match value.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (value, None),
    };
    if !valid_date(date) {
        return None;
    }
    let Some(time) = time else {
        return Some(weavon_data::concat2(date, "T00:00:00Z"));
    };
    let (clock, zone) = match time.find(['Z', '+', '-']) {
        Some(index) => time.split_at(index),
        None => (time, ""),
    };
    let (seconds, fraction) = match clock.split_once('.') {
        Some((seconds, fraction)) => (seconds, Some(fraction)),
        None => (clock, None),
    };
    let valid_fraction = fraction
        .is_none_or(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    let valid_zone = match zone.as_bytes() {
        [] | [b'Z'] => true,
        [b'+' | b'-', ..] => fields(zone.at(1..), ':', &[2, 2])
            .is_some_and(|[hours, minutes, ..]| (hours, minutes) <= (14, 0) && minutes < 60),
        _ => false,
    };
    let valid_clock = fields(seconds, ':', &[2, 2, 2])
        .is_some_and(|[hours, minutes, seconds]| hours < 24 && minutes < 60 && seconds < 60);
    (valid_clock && valid_fraction && valid_zone).then(|| value.to_owned())
}

/// Returns `true` when `value` is a calendar date in the form `YYYY-MM-DD`.
fn valid_date(value: &str) -> bool {
    let Some([year, month, day]) = fields(value, '-', &[4, 2, 2]) else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day)
}

/// Splits `value` at `separator` into fields with exactly the digit counts
/// of `widths`, and returns their values. Unused places are 0.
fn fields(value: &str, separator: char, widths: &[usize]) -> Option<[u32; 3]> {
    let mut out = [0; 3];
    let mut parts = value.split(separator);
    for (slot, width) in out.iter_mut().zip(widths) {
        let part = parts.next()?;
        if part.len() != *width || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// Returns the accent color and the fill color of a callout kind.
fn colors(kind: &CalloutKind) -> (&'static str, &'static str) {
    match kind {
        CalloutKind::Note | CalloutKind::Custom(_) => ("448AFF", "ECF3FF"),
        CalloutKind::Tip => ("00BFA5", "E5F8F6"),
        CalloutKind::Important => ("8250DF", "F3EEFC"),
        CalloutKind::Warning => ("FF9100", "FFF4E5"),
        CalloutKind::Caution | CalloutKind::Danger => ("FF1744", "FFE9EC"),
        CalloutKind::Info | CalloutKind::Todo => ("00B8D4", "E5F8FB"),
        CalloutKind::Abstract => ("00B0FF", "E5F7FF"),
        CalloutKind::Success => ("00C853", "E5F9EE"),
        CalloutKind::Question => ("64DD17", "EFFCE8"),
        CalloutKind::Failure | CalloutKind::Bug => ("F50057", "FEE5EE"),
        CalloutKind::Example => ("7C4DFF", "F2EDFF"),
        CalloutKind::Quote => ("9E9E9E", "F5F5F5"),
    }
}
