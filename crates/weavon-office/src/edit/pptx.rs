use std::collections::BTreeMap;

use weavon_core::locator::{BlockNo, FormatFamily, PageNo, Part};
use weavon_core::{BinaryReader, Context, ReaderOptions};

use super::fill::Tally;
use super::opc::refuse_strict;
use super::session::Session;
use super::types::{
    Budget, EditError, EditErrorKind, EditOptions, EditOutcome, EditResult, FillMode,
    invalid_value, not_found,
};
use crate::pptx::PptxReader;

pub(crate) mod chart;
mod deck;
mod new_slide;
mod slides;
mod text;

use deck::{Deck, Holder, SlideText, block};
use text::{SlideChange, TextOp};

/// The paragraphs that a text edit of a PPTX file changes.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextTarget {
    /// A locator part. `pN/bM` is block `M` of slide `N`. `pN` is each
    /// block of slide `N`, and only [`PptxEdit::ReplaceText`] takes it.
    ///
    /// The blocks of a slide are its DrawingML paragraphs in document
    /// order, in shapes and in table cells, then the paragraphs of its notes
    /// slide. An empty paragraph is a block, so a text edit never changes
    /// the number of a block. A paragraph in `mc:Fallback` is not a block,
    /// because it repeats the content of `mc:Choice`.
    Part(Part),
    /// The paragraphs of the shape with the `p:cNvPr` id `shape` on slide
    /// `slide`, or on its notes slide when `notes` is true. `paragraph`
    /// selects one paragraph of the shape, counted from 1. `None` selects
    /// each paragraph, and only [`PptxEdit::ReplaceText`] takes it.
    Shape {
        /// The slide.
        slide: PageNo,
        /// The shape id. It must occur once on the slide or the notes slide.
        shape: u32,
        /// The paragraph of the shape, or `None` for each paragraph.
        paragraph: Option<BlockNo>,
        /// Selects the notes slide of the slide.
        notes: bool,
    },
}

/// One edit of a PPTX file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PptxEdit {
    /// Sets the text of one paragraph. The text goes into the first run of
    /// the paragraph and keeps its properties. A `\n` becomes a DrawingML
    /// break. The edit removes the fields of the paragraph, such as a slide
    /// number, so that the paragraph shows only the new text.
    SetText {
        /// The paragraph.
        target: TextTarget,
        /// The new text. It cannot hold a carriage return.
        text: String,
    },
    /// Replaces `find` with `replace` in the paragraphs of `target`. A
    /// match can cross runs but not paragraphs. With `all` false, `find`
    /// must occur exactly once.
    ReplaceText {
        /// The paragraphs.
        target: TextTarget,
        /// The text to find.
        find: String,
        /// The new text.
        replace: String,
        /// Replaces each match.
        all: bool,
    },
    /// Adds a copy of slide `slide`, a `pN` part, so that the copy is
    /// slide `to` of the result. The copy shares the layout and the media
    /// of the slide, and gets its own copy of the notes slide.
    DuplicateSlide {
        /// The slide to copy.
        slide: Part,
        /// The position of the copy in the result.
        to: PageNo,
    },
    /// Adds a new slide so that it is slide `to` of the result. The slide
    /// takes the layout of the slide before it, or of the first slide when
    /// it goes first. The title goes into the title placeholder of the
    /// layout, and each line of `body` becomes one paragraph of the body
    /// placeholder. A layout without such a placeholder gives a text box in
    /// its place, and an empty `body` gives no body. A `\n` becomes a
    /// DrawingML break.
    InsertSlide {
        /// The position of the new slide in the result.
        to: PageNo,
        /// The title.
        title: String,
        /// The lines of the body.
        body: Vec<String>,
    },
    /// Removes slide `slide`, a `pN` part, with its notes slide.
    DeleteSlide {
        /// The slide.
        slide: Part,
    },
    /// Moves slide `slide`, a `pN` part, to the position `to`.
    MoveSlide {
        /// The slide.
        slide: Part,
        /// The new position.
        to: PageNo,
    },
}

/// Applies `edit` to the PPTX file `bytes`.
///
/// The edit changes only the parts that it must change, and copies each
/// other archive entry byte for byte. Before it returns, it opens the result
/// again and checks the edited content and the copied entries.
///
/// # Errors
///
/// Returns an [`EditError`] with a stable code, for example
/// `E_ADDRESS_STALE` when the bytes do not have the expected digest of
/// `options`, or `E_NOT_FOUND` for a slide or a block that does not exist.
pub fn edit_pptx(
    bytes: &[u8],
    edit: &PptxEdit,
    options: &EditOptions,
) -> Result<EditOutcome, EditError> {
    apply(bytes, edit, options).map_err(|error| error.in_source(options.source_id()))
}

/// Replaces each `{{key}}` placeholder of each slide and notes slide of the
/// PPTX file `bytes` with the value of `key`. Spaces around the key do not
/// count. A placeholder can cross runs, and its value takes the properties
/// of the run where the placeholder starts. A slide with no placeholder
/// keeps its bytes.
///
/// # Errors
///
/// Returns an [`EditError`]. In [`FillMode::Strict`], a placeholder with no
/// value gives `E_UNFILLED_PLACEHOLDER`.
pub fn fill_pptx(
    bytes: &[u8],
    values: &BTreeMap<String, String>,
    mode: FillMode,
    options: &EditOptions,
) -> Result<EditOutcome, EditError> {
    fill(bytes, values, mode, options).map_err(|error| error.in_source(options.source_id()))
}

fn apply(bytes: &[u8], edit: &PptxEdit, options: &EditOptions) -> EditResult<EditOutcome> {
    let mut session = Session::open(bytes, options, target_part(edit))?;
    let deck = Deck::open(&mut session.parts)?;
    let mut budget = Budget::new(options.limits());
    match edit {
        PptxEdit::SetText { target, text } => {
            let (page, targets) = resolve(&mut session, &deck, target, Reach::One)?;
            let op = TextOp::Set(text);
            let change = text::edit_slide(&mut session, &deck, page, &targets, &op, &mut budget)?;
            finish_text(session, bytes, vec![change])
        }
        PptxEdit::ReplaceText {
            target,
            find,
            replace,
            all,
        } => {
            if find.is_empty() {
                return Err(invalid_value("The text to find is empty"));
            }
            let (page, targets) = resolve(&mut session, &deck, target, Reach::Many)?;
            let text = SlideText::load(&mut session.parts, deck.slide(page)?)?.texts()?;
            let found: Vec<(usize, usize)> = targets
                .iter()
                .filter_map(|&idx| Some((idx, text.get(idx)?.matches(find.as_str()).count())))
                .filter(|&(_, count)| count > 0)
                .collect();
            match found.iter().map(|&(_, count)| count).sum::<usize>() {
                0 => return Err(not_found(format!("The text {find:?} does not occur"))),
                1 => {}
                _ if *all => {}
                count => {
                    let mut error = EditError::new(
                        EditErrorKind::AmbiguousLocator,
                        format!("The text {find:?} occurs {count} times, not once"),
                    );
                    for (idx, count) in found {
                        error = error.with_secondary(
                            session.locator(block(page, idx)?)?,
                            format!("The block has {count} of the matches"),
                        );
                    }
                    return Err(error);
                }
            }
            let changed: Vec<usize> = found.iter().map(|&(idx, _)| idx).collect();
            let op = TextOp::Replace { find, replace };
            let change = text::edit_slide(&mut session, &deck, page, &changed, &op, &mut budget)?;
            finish_text(session, bytes, vec![change])
        }
        PptxEdit::DuplicateSlide { slide, to } => {
            let page = slide_page(slide)?;
            let order = slides::duplicate(&mut session, &deck, page, *to)?;
            session.finish(read_deck, bytes, |output, limits| {
                slides::check(output, limits, &order)
            })
        }
        PptxEdit::InsertSlide { to, title, body } => {
            refuse_strict(&deck.presentation)?;
            budget.take(title.len() + body.iter().map(String::len).sum::<usize>())?;
            let order = slides::insert(&mut session, &deck, *to, title, body)?;
            let mut expected = vec![title.clone()];
            expected.extend(body.iter().cloned());
            let change = SlideChange {
                page: *to,
                expected,
            };
            session.finish(read_deck, bytes, |output, limits| {
                slides::check(output, limits, &order)?;
                text::check(output, limits, &[change])
            })
        }
        PptxEdit::DeleteSlide { slide } => {
            let order = slides::delete(&mut session, &deck, slide_page(slide)?)?;
            session.finish(read_deck, bytes, |output, limits| {
                slides::check(output, limits, &order)
            })
        }
        PptxEdit::MoveSlide { slide, to } => {
            let order = slides::move_slide(&mut session, &deck, slide_page(slide)?, *to)?;
            session.finish(read_deck, bytes, |output, limits| {
                slides::check(output, limits, &order)
            })
        }
    }
}

pub(super) fn read_deck(bytes: &[u8], context: &mut Context) -> weavon_core::Result<()> {
    PptxReader
        .read(bytes, &ReaderOptions::default(), context)
        .map(drop)
}

fn target_part(edit: &PptxEdit) -> Option<&Part> {
    match edit {
        PptxEdit::SetText {
            target: TextTarget::Part(part),
            ..
        }
        | PptxEdit::ReplaceText {
            target: TextTarget::Part(part),
            ..
        }
        | PptxEdit::DuplicateSlide { slide: part, .. }
        | PptxEdit::DeleteSlide { slide: part }
        | PptxEdit::MoveSlide { slide: part, .. } => Some(part),
        PptxEdit::SetText { .. } | PptxEdit::ReplaceText { .. } | PptxEdit::InsertSlide { .. } => {
            None
        }
    }
}

fn fill(
    bytes: &[u8],
    values: &BTreeMap<String, String>,
    mode: FillMode,
    options: &EditOptions,
) -> EditResult<EditOutcome> {
    let mut session = Session::open(bytes, options, None)?;
    let deck = Deck::open(&mut session.parts)?;
    let mut tally = Tally::new(values);
    let mut budget = Budget::new(options.limits());
    let changes = text::fill_deck(&mut session, &deck, values, &mut tally, &mut budget)?;
    session.fill = Some(tally.finish(mode)?);
    finish_text(session, bytes, changes)
}

fn finish_text(
    session: Session<'_>,
    bytes: &[u8],
    changes: Vec<SlideChange>,
) -> EditResult<EditOutcome> {
    session.finish(read_deck, bytes, |output, limits| {
        text::check(output, limits, &changes)
    })
}

fn slide_page(part: &Part) -> EditResult<PageNo> {
    check_family(part)?;
    match part {
        Part::Page { page } => Ok(*page),
        _ => Err(EditError::new(
            EditErrorKind::InvalidLocator,
            format!("A slide edit takes a slide `pN`, not `{part}`"),
        )),
    }
}

fn check_family(part: &Part) -> EditResult<()> {
    part.check_family(FormatFamily::FixedPages)
        .map_err(|error| EditError::new(EditErrorKind::InvalidLocator, error.to_string()))
}

/// The number of paragraphs that a text edit takes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    One,
    Many,
}

fn resolve(
    session: &mut Session<'_>,
    deck: &Deck,
    target: &TextTarget,
    reach: Reach,
) -> EditResult<(PageNo, Vec<usize>)> {
    let (page, targets) = match target {
        TextTarget::Part(part) => {
            check_family(part)?;
            match part {
                Part::Block { page, block } => {
                    let text = SlideText::load(&mut session.parts, deck.slide(*page)?)?;
                    let idx = usize::try_from(block.get() - 1).unwrap_or(usize::MAX);
                    if idx >= text.paras.len() {
                        let locator = session.locator(part.clone())?;
                        return Err(not_found(format!(
                            "Slide {page} has {} blocks, so it has no block {block}",
                            text.paras.len()
                        ))
                        .at(locator));
                    }
                    (*page, vec![idx])
                }
                Part::Page { page } if reach == Reach::Many => {
                    let text = SlideText::load(&mut session.parts, deck.slide(*page)?)?;
                    (*page, (0..text.paras.len()).collect())
                }
                _ => {
                    return Err(EditError::new(
                        EditErrorKind::InvalidLocator,
                        format!("A text edit of one paragraph takes `pN/bM`, not `{part}`"),
                    ));
                }
            }
        }
        TextTarget::Shape {
            slide,
            shape,
            paragraph,
            notes,
        } => {
            if reach == Reach::One && paragraph.is_none() {
                return Err(EditError::new(
                    EditErrorKind::InvalidLocator,
                    "A text edit of one paragraph needs the paragraph of the shape",
                ));
            }
            let text = SlideText::load(&mut session.parts, deck.slide(*slide)?)?;
            let holder = if *notes { Holder::Notes } else { Holder::Slide };
            let targets = text.shape_paragraph(session, *slide, holder, *shape, *paragraph)?;
            (*slide, targets)
        }
    };
    if targets.is_empty() {
        return Err(not_found(format!("Slide {page} has no paragraph to edit")));
    }
    Ok((page, targets))
}
