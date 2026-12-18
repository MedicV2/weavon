//! Page footnotes.
//!
//! The layout reserves room for a note when it accepts the body line or
//! table row that shows the call, so the call and the start of its note
//! share one page. A note that does not fit continues on the next pages.
//! The notes draw after the body, at the foot of each page.

use std::collections::VecDeque;
use weavon_ast::slicing::SliceExt as _;

use super::*;

mod paint;
mod plan;

use plan::{Admission, NotePlan, Room, fill, propose};

/// Where the embedded engine puts the text of each note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum NotePlacement {
    /// At the foot of the page that shows the call.
    Footnotes,
    /// In one section after the body.
    Endnotes,
}

/// Reads the `pdf-notes` option. Compatibility mode keeps the end section.
pub(in super::super) fn note_placement(
    value: Option<&str>,
    native: bool,
    context: &mut Context,
) -> NotePlacement {
    if !native {
        return NotePlacement::Endnotes;
    }
    match value.map(str::trim) {
        None => NotePlacement::Footnotes,
        Some(name)
            if ["footnotes", "footnote"]
                .iter()
                .any(|v| name.eq_ignore_ascii_case(v)) =>
        {
            NotePlacement::Footnotes
        }
        Some(name)
            if ["endnotes", "endnote"]
                .iter()
                .any(|v| name.eq_ignore_ascii_case(v)) =>
        {
            NotePlacement::Endnotes
        }
        Some(name) => {
            context.emit_diagnostic(
                Diagnostic::warning(
                    "W_PDF_NOTES_INVALID",
                    concat_parts(&[
                        "The embedded PDF engine does not recognize the pdf-notes value '",
                        name,
                        "' and puts the notes at the foot of each page.",
                    ]),
                )
                .with_help("Use footnotes or endnotes."),
            );
            NotePlacement::Footnotes
        }
    }
}

/// The state of the note flow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    /// The body flows and the lines admit their notes.
    #[default]
    Body,
    /// A note is measured or drawn. The flow keeps the page bottom of the
    /// note area and never breaks the page.
    Note,
    /// The notes are drawn. A note that a note block registered late goes
    /// to the end section.
    Done,
}

/// The notes of one page.
struct PageNotes {
    /// The lowest body position of the columns and positions that the
    /// flow left on this page.
    low: f64,
    /// The height of the note area above the bottom margin.
    reserved: f64,
    parts: Vec<Part>,
}

impl Default for PageNotes {
    fn default() -> Self {
        PageNotes {
            low: f64::INFINITY,
            reserved: 0.0,
            parts: Vec::new(),
        }
    }
}

/// A run of units of one note on one page.
#[derive(Clone, Debug)]
struct Part {
    note: usize,
    units: Range<usize>,
}

/// The page notes of one layout pass.
#[derive(Default)]
pub(super) struct Footnotes<'d> {
    phase: Phase,
    /// The plan of each note, by note index.
    plans: Vec<Option<NotePlan<'d>>>,
    /// The `/Note` element of each admitted note.
    elems: Vec<Option<usize>>,
    pages: Vec<PageNotes>,
    /// The notes that continue on the next pages, with their next unit.
    pending: VecDeque<(usize, usize)>,
    /// The notes that start on a later page than their call because the
    /// page was too small.
    carried: Vec<usize>,
}

impl Footnotes<'_> {
    pub(super) fn reserved(&self, page: usize) -> f64 {
        self.pages.get(page).map_or(0.0, |notes| notes.reserved)
    }

    pub(super) fn in_note(&self) -> bool {
        self.phase == Phase::Note
    }

    fn low(&self, page: usize) -> f64 {
        self.pages
            .get(page)
            .map_or(f64::INFINITY, |notes| notes.low)
    }

    fn has_parts(&self, page: usize) -> bool {
        self.pages
            .get(page)
            .is_some_and(|notes| !notes.parts.is_empty())
    }

    fn is_admitted(&self, id: usize) -> bool {
        self.elems.get(id).is_some_and(Option::is_some)
    }

    fn heights(&self, id: usize) -> &[f64] {
        self.plans
            .get(id)
            .and_then(Option::as_ref)
            .map_or(&[], |plan| plan.heights.as_slice())
    }

    fn page_mut(&mut self, page: usize) -> &mut PageNotes {
        if self.pages.len() <= page {
            self.pages.resize_with(page + 1, PageNotes::default);
        }
        self.pages.at_mut(page)
    }
}

/// The flow state that a note does not inherit from the body around its call.
struct NoteScope {
    phase: Phase,
    mods: Vec<Mod>,
    dir_stack: Vec<Direction>,
    ancestor_classes: Vec<String>,
    ancestor_ids: Vec<String>,
    marker: Option<Marker>,
    list_depth: usize,
    frames: Vec<Frame>,
    frame_z: usize,
    outer_frame_pad: f64,
    columns_on: bool,
    x_ref_left: f64,
    w_ref: f64,
}

impl<'d> Layout<'d, '_> {
    fn enter_note(&mut self) -> NoteScope {
        let dir_stack = self.s.dir.into_iter().collect();
        NoteScope {
            phase: std::mem::replace(&mut self.foot.phase, Phase::Note),
            mods: std::mem::take(&mut self.mods),
            dir_stack: std::mem::replace(&mut self.dir_stack, dir_stack),
            ancestor_classes: std::mem::take(&mut self.ancestor_classes),
            ancestor_ids: std::mem::take(&mut self.ancestor_ids),
            marker: self.marker.take(),
            list_depth: std::mem::take(&mut self.list_depth),
            frames: std::mem::take(&mut self.frames),
            frame_z: std::mem::take(&mut self.frame_z),
            outer_frame_pad: std::mem::take(&mut self.outer_frame_pad),
            columns_on: std::mem::take(&mut self.columns_on),
            x_ref_left: self.x_ref_left,
            w_ref: self.w_ref,
        }
    }

    fn leave_note(&mut self, scope: NoteScope) {
        self.foot.phase = scope.phase;
        self.mods = scope.mods;
        self.dir_stack = scope.dir_stack;
        self.ancestor_classes = scope.ancestor_classes;
        self.ancestor_ids = scope.ancestor_ids;
        self.marker = scope.marker;
        self.list_depth = scope.list_depth;
        self.frames = scope.frames;
        self.frame_z = scope.frame_z;
        self.outer_frame_pad = scope.outer_frame_pad;
        self.columns_on = scope.columns_on;
        self.x_ref_left = scope.x_ref_left;
        self.w_ref = scope.w_ref;
    }

    /// Records the lowest body position on `page` before the flow leaves a
    /// column or position there, so a later note does not cover it.
    pub(super) fn leave_position(&mut self, page: usize) {
        if self.s.notes == NotePlacement::Footnotes && self.foot.phase == Phase::Body {
            let low = self.y - self.reserved_bottom_pad();
            let notes = self.foot.page_mut(page);
            notes.low = notes.low.min(low);
        }
    }

    /// Returns the notes that `lines` call and that no earlier line
    /// admitted, in logical order.
    pub(super) fn note_calls<'l>(&self, lines: impl IntoIterator<Item = &'l Line>) -> Vec<usize> {
        let mut calls = Vec::new();
        if self.notes.is_empty()
            || self.s.notes != NotePlacement::Footnotes
            || self.foot.phase != Phase::Body
        {
            return calls;
        }
        for seg in lines.into_iter().flat_map(|line| &line.segs) {
            if let Some(link) = self.ts.style(seg.style).link
                && let Some(LinkInfo {
                    target: LinkTarget::Note(id),
                    ..
                }) = self.links.get(link)
                && !self.foot.is_admitted(*id)
                && !calls.contains(id)
            {
                calls.push(*id);
            }
        }
        calls
    }

    /// Reserves room for the notes that `line` calls when the line of
    /// `height` goes at the current position. Returns `false` after it
    /// moves the flow to the next column or page instead.
    pub(super) fn admit_notes(&mut self, line: &Line, height: f64) -> Result<bool> {
        let calls = self.note_calls(slice::from_ref(line));
        if calls.is_empty() || self.reserve_notes(&calls, height, false)? {
            return Ok(true);
        }
        self.new_page()?;
        Ok(false)
    }

    /// Reserves room for the notes `calls` under a body unit of `height` at
    /// the current position. Returns `false` when the unit must move. The
    /// unit also moves while an earlier note continues, because the parts of
    /// that note fill the note area of each page until it ends. With
    /// `force`, the notes start here or on the next pages.
    pub(super) fn reserve_notes(
        &mut self,
        calls: &[usize],
        height: f64,
        force: bool,
    ) -> Result<bool> {
        if !self.foot.pending.is_empty() {
            return Ok(false);
        }
        let ids = self.plan_calls(calls)?;
        let page = self.page;
        let floor = self.bottom();
        let first = !self.foot.has_parts(page);
        let empty_page = self.at_physical_page_top()
            && first
            && self.foot.reserved(page) <= 0.0
            && self.foot.low(page).is_infinite();
        let room = Room {
            here: (self.y - height - self.content_bottom()).min(self.foot.low(page) - floor),
            fresh: self.top()
                - self.page_geom(page).bottom
                - 2.0 * self.reserved_bottom_pad()
                - height,
            first,
            last_chance: force || empty_page,
        };
        let heights: Vec<&[f64]> = ids.iter().map(|&id| self.foot.heights(id)).collect();
        match propose(&heights, self.note_metrics(), room) {
            Admission::Fit { taken, height } => {
                self.commit_notes(&ids, &taken, height, true);
                Ok(true)
            }
            Admission::Advance => Ok(false),
        }
    }

    /// Plans the notes `calls` and the notes that they call, in order.
    fn plan_calls(&mut self, calls: &[usize]) -> Result<Vec<usize>> {
        let mut ids = Vec::new();
        let mut work: Vec<usize> = calls.iter().rev().copied().collect();
        while let Some(id) = work.pop() {
            if ids.contains(&id) {
                continue;
            }
            self.plan_note(id)?;
            ids.push(id);
            if let Some(Some(plan)) = self.foot.plans.get(id) {
                work.extend(plan.nested.clone().rev());
            }
        }
        Ok(ids)
    }

    /// Gives each note its `/Note` element and puts the first `taken`
    /// units of each note on the current page.
    fn commit_notes(&mut self, ids: &[usize], taken: &[usize], height: f64, warn: bool) {
        let parent = self.tags.note_parent();
        let page = self.page;
        for (&id, &count) in ids.iter().zip(taken) {
            let elem = self.tags.create("Note", parent);
            if self.foot.elems.len() <= id {
                self.foot.elems.resize(id + 1, None);
            }
            if let Some(slot) = self.foot.elems.get_mut(id) {
                *slot = Some(elem);
            }
            if count > 0 {
                self.foot.page_mut(page).parts.push(Part {
                    note: id,
                    units: 0..count,
                });
            }
            if count < self.foot.heights(id).len() {
                self.foot.pending.push_back((id, count));
            }
            if count == 0 && warn {
                self.foot.carried.push(id);
            }
        }
        self.foot.page_mut(page).reserved += height;
    }

    /// Puts the parts of continuing notes under the body position of the
    /// current page. Returns `true` when no body line fits above them.
    pub(super) fn drain_notes(&mut self, fresh: bool) -> Result<bool> {
        if self.foot.pending.is_empty() || self.s.notes != NotePlacement::Footnotes {
            return Ok(false);
        }
        let page = self.page;
        let ceiling = self.y.min(self.foot.low(page));
        let room = ceiling - self.content_bottom();
        let first = !self.foot.has_parts(page);
        let rests: Vec<&[f64]> = self
            .foot
            .pending
            .iter()
            .map(|&(id, next)| self.foot.heights(id).get(next..).unwrap_or(&[]))
            .collect();
        let (taken, height) = fill(&rests, first, room, self.note_metrics());
        if taken.is_empty() {
            if fresh {
                return Err(pdf_err(cat_u(
                    "A part of footnote ",
                    self.foot.pending.front().map_or(0, |&(id, _)| id + 1) as u64,
                    " is taller than the page. Make the note shorter or use -V pdf-notes=endnotes.",
                )));
            }
            return Ok(false);
        }
        for count in taken {
            let Some((id, next)) = self.foot.pending.pop_front() else {
                break;
            };
            self.foot.page_mut(page).parts.push(Part {
                note: id,
                units: next..next + count,
            });
            if next + count < self.foot.heights(id).len() {
                self.foot.pending.push_front((id, next + count));
            }
        }
        self.foot.page_mut(page).reserved += height;
        Ok(self.y - self.content_bottom() < self.body_lh())
    }

    /// Places the notes after the body: the calls that no line admitted,
    /// the continuations, and then the drawing. In end note mode, or for a
    /// note that a note block registers, draws the end section.
    pub(super) fn finish_notes(&mut self) -> Result<()> {
        if self.s.notes == NotePlacement::Endnotes {
            return self.endnotes(0);
        }
        let orphans: Vec<usize> = (0..self.notes.len())
            .filter(|&id| !self.foot.is_admitted(id))
            .collect();
        if !orphans.is_empty() {
            let ids = self.plan_calls(&orphans)?;
            let carry = vec![0; ids.len()];
            self.commit_notes(&ids, &carry, 0.0, false);
        }
        self.drain_notes(false)?;
        while !self.foot.pending.is_empty() {
            self.new_physical_page()?;
        }
        self.warn_carried();
        let painted = self.notes.len();
        self.paint_notes()?;
        self.foot.phase = Phase::Done;
        self.endnotes(painted)
    }

    fn warn_carried(&mut self) {
        if self.foot.carried.is_empty() {
            return;
        }
        let numbers: Vec<String> = self
            .foot
            .carried
            .iter()
            .map(|id| (id + 1).to_string())
            .collect();
        self.pending_diagnostics.push(
            Diagnostic::warning(
                "W_PDF_FOOTNOTE_MOVED",
                concat_parts(&[
                    "The page is too small for the start of footnote ",
                    &numbers.join(", "),
                    " under its call, so the note starts on a later page.",
                ]),
            )
            .with_help("Use a larger page, smaller margins or -V pdf-notes=endnotes."),
        );
    }
}
