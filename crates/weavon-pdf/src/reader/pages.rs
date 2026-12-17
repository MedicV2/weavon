use std::iter::FusedIterator;

use weavon_core::{Context, Diagnostic, Password, Result};
use weavon_pages::{
    DocumentSummary, DocumentSummaryBuilder, Page, PageBoxes, PageNumber, Rect, Rotation,
    Transform2D,
};

use super::budget::Budget;
use super::content::{self, ResourceCache};
use super::document::{self, Document};
use crate::{PdfResult, pdf_err};

/// Opens a PDF file to read its positioned pages, one page at a time.
///
/// Each [`Page`] is in display space. Its unit is the point, its origin is
/// the top left of the visible crop box after the `/Rotate` turn, and y goes
/// down. A page with a `/UserUnit` of `u` has `u` points for each unit of
/// user space, so its boxes and its items are `u` times larger. The page
/// has its glyph runs, paths and images in paint order. The reader resolves
/// the `/MediaBox`, `/CropBox` and `/Rotate` that a page takes from the
/// nodes above it in the page tree.
///
/// The reader has the limits of [`crate::read_pdf`]. The items of one page,
/// with their dash arrays, glyphs and text, use at most the output size
/// limit of `context`. A page that reaches a limit keeps the items before
/// the limit, and [`PdfPages::diagnostics`] then has a warning
/// [`crate::PAGE_TRUNCATED_DIAGNOSTIC_CODE`].
///
/// ```
/// # fn run(bytes: &[u8]) -> weavon_core::Result<()> {
/// let context = weavon_core::Context::pure();
/// let mut pages = weavon_pdf::extract_pdf_pages(bytes, &context)?;
/// for page in pages.by_ref() {
///     let page = page?;
///     println!("page {} has {} items", page.number.get(), page.items.len());
/// }
/// let summary = pages.finish()?;
/// println!("body text is {:?} pt", summary.dominant_body_font_size());
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// [`weavon_core::Error::Parse`] for input that is not PDF, for an
/// encrypted file that the empty password does not open, and for input
/// above the reader limits.
/// [`weavon_core::Error::Cancelled`] or [`weavon_core::Error::Timeout`] when
/// the cancel token or the deadline of `context` stops the reader.
pub fn extract_pdf_pages<'a>(bytes: &'a [u8], context: &'a Context) -> Result<PdfPages<'a>> {
    let mut document = Document::open(bytes, context, &Password::default())?;
    let pages = document.pages()?;
    Ok(PdfPages {
        document,
        pages,
        next: 0,
        cache: ResourceCache::default(),
        budget: Budget::new(context),
        max_output: usize::try_from(context.limits.max_output_size).unwrap_or(usize::MAX),
        summary: DocumentSummaryBuilder::default(),
        diagnostics: Vec::new(),
        done: false,
    })
}

/// The pages of a PDF file in order, from [`extract_pdf_pages`].
///
/// Each item is one page, or the error that stopped the pages. The pages
/// stop after an error. Before each page, the iterator checks the cancel
/// token and the deadline of the [`Context`], so a cancelled conversion
/// gives [`weavon_core::Error::Cancelled`].
///
/// [`PdfPages::summary`] gives the facts of the pages so far.
/// [`PdfPages::finish`] reads the remaining pages and gives the facts of all
/// read pages.
pub struct PdfPages<'a> {
    document: Document<'a>,
    pages: Vec<document::Page>,
    next: usize,
    cache: ResourceCache,
    budget: Budget,
    max_output: usize,
    summary: DocumentSummaryBuilder,
    diagnostics: Vec<Diagnostic>,
    done: bool,
}

impl PdfPages<'_> {
    /// The number of pages of the file.
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// The facts of the pages that the iterator gave so far, in
    /// [`weavon_pages::AnalysisMode::PageLocalStream`].
    pub fn summary(&self) -> DocumentSummary {
        self.summary.snapshot()
    }

    /// The warnings of the pages that the iterator gave so far.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Reads each page that the iterator did not give, and returns the
    /// facts of all read pages in
    /// [`weavon_pages::AnalysisMode::DocumentSummary`]. After the iterator
    /// gives an error, or a work limit stops the pages, the facts include
    /// only the pages before the stop.
    ///
    /// # Errors
    ///
    /// The first error of a page that the iterator did not give.
    pub fn finish(mut self) -> Result<DocumentSummary> {
        for page in self.by_ref() {
            page?;
        }
        Ok(self.summary.finish())
    }

    fn read(&mut self, index: usize, number: PageNumber) -> PdfResult<Page> {
        self.document.check_deadline()?;
        let page = &self.pages[index];
        let unit = user_unit(&mut self.document, page)?;
        let boxes = page_boxes(&mut self.document, page, unit)?;
        let (width, height) = boxes.display_size();
        let no_size = || pdf_err(format!("page {}: the page has no size", index + 1));
        let visible = Rect::new(0.0, 0.0, width, height).ok_or_else(no_size)?;
        let page_to_display = Transform2D::new([unit as f32, 0.0, 0.0, unit as f32, 0.0, 0.0])
            .and_then(|scale| scale.multiply(boxes.pdf_to_display_transform()))
            .ok_or_else(no_size)?;
        let (content, items) = content::interpret_items(
            &mut self.document,
            &mut self.cache,
            &mut self.budget,
            page,
            page_to_display,
            visible,
            self.max_output,
        )?;
        if content.skipped_streams > 0 {
            self.diagnostics.push(super::skipped_streams_warning(
                index,
                content.skipped_streams,
            ));
        }
        if self.budget.exhausted {
            let after = self.pages.len() - index - 1;
            self.diagnostics
                .push(super::document_truncated_warning(index, after));
            self.done = true;
        } else if content.truncated {
            self.diagnostics.push(super::page_truncated_warning(index));
        }
        let mut out = Page::new(number, boxes);
        out.items = items;
        Ok(out)
    }
}

impl Iterator for PdfPages<'_> {
    type Item = Result<Page>;

    fn next(&mut self) -> Option<Result<Page>> {
        let index = self.next;
        if self.done || index >= self.pages.len() {
            self.done = true;
            return None;
        }
        let number = u32::try_from(index + 1).ok().and_then(PageNumber::new)?;
        self.next += 1;
        let page = self.read(index, number).map_err(Into::into);
        match &page {
            Ok(page) => self.summary.observe(page),
            Err(_) => self.done = true,
        }
        Some(page)
    }
}

impl FusedIterator for PdfPages<'_> {}

const MAX_COORDINATE: f64 = 1.0e6;
/// The largest `/UserUnit` (ISO 32000-1, Annex C).
const MAX_USER_UNIT: f64 = 75_000.0;

/// The `/UserUnit` of a page is the number of points in one unit of user
/// space (ISO 32000-1, Table 30).
fn user_unit(document: &mut Document<'_>, page: &document::Page) -> PdfResult<f64> {
    let unit = document.lookup(&page.dict, "UserUnit")?.as_f64();
    Ok(unit
        .filter(|unit| *unit > 0.0 && *unit <= MAX_USER_UNIT)
        .unwrap_or(1.0))
}

fn rect([x0, y0, x1, y1]: [f64; 4], unit: f64) -> Option<Rect> {
    let edge = |value: f64| (value.clamp(-MAX_COORDINATE, MAX_COORDINATE) * unit) as f32;
    Rect::new(edge(x0), edge(y0), edge(x1), edge(y1))
}

fn page_boxes(
    document: &mut Document<'_>,
    page: &document::Page,
    unit: f64,
) -> PdfResult<PageBoxes> {
    let rect = |rectangle| rect(rectangle, unit);
    let media = rect(page.media_box).ok_or_else(|| pdf_err("the media box is not a rectangle"))?;
    let mut boxes = PageBoxes::new(media);
    if let Some(crop) = page.crop_box.and_then(rect) {
        boxes = boxes.with_crop(crop);
    }
    let mut rect_of = |key| -> PdfResult<Option<Rect>> {
        Ok(match page.dict.get(key) {
            Some(object) => document.rectangle(object)?.and_then(rect),
            None => None,
        })
    };
    if let Some(bleed) = rect_of("BleedBox")? {
        boxes = boxes.with_bleed(bleed);
    }
    if let Some(trim) = rect_of("TrimBox")? {
        boxes = boxes.with_trim(trim);
    }
    if let Some(art) = rect_of("ArtBox")? {
        boxes = boxes.with_art(art);
    }
    let rotation = Rotation::from_degrees(page.rotate).unwrap_or_default();
    Ok(boxes.with_rotation(rotation))
}
