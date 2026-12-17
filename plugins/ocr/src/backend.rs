//! The seam between the pure pipeline and a recognition engine.
//!
//! A backend owns only the two model steps: the text probability map of a
//! page, and the class probabilities of each text line. The pipeline owns
//! the rest: preprocessing, the boxes, the line tensors, CTC decoding, the
//! layout and the Pandoc JSON. So each backend gets the same geometry and
//! the same decoder.

use crate::ctc::{ClassProbs, Dictionary};
use crate::detect::ProbMap;
use crate::error::Result;
use crate::glyph::{CELL_WIDTH, read_line};
use crate::image::Rect;
use crate::preprocess::PreparedPage;
use crate::tensor::LineTensor;

/// A recognition engine.
pub trait OcrBackend {
    /// Returns the text probability map of `page`.
    ///
    /// # Errors
    ///
    /// A failure of the engine.
    fn detect(&mut self, page: &PreparedPage) -> Result<ProbMap>;

    /// Returns the class probabilities of each line, in the order of
    /// `lines`.
    ///
    /// # Errors
    ///
    /// A failure of the engine, or output of the wrong shape.
    fn recognize(&mut self, lines: &[LineTensor]) -> Result<Vec<ClassProbs>>;

    /// Returns the dictionary of the classes.
    fn dictionary(&self) -> &Dictionary;
}

/// The pure-Rust reference backend. It reads the reference code glyphs of
/// [`crate::glyph`] with no model, so the full pipeline runs offline and
/// gives the same output on each machine.
pub struct ReferenceBackend {
    dictionary: Dictionary,
}

const STEP_PIXELS: usize = 4;

const WIDEN_PER_HEIGHT: f64 = 0.35;

impl ReferenceBackend {
    /// Returns a backend that reads glyphs of `dictionary`.
    pub fn new(dictionary: Dictionary) -> ReferenceBackend {
        ReferenceBackend { dictionary }
    }
}

impl OcrBackend for ReferenceBackend {
    fn detect(&mut self, page: &PreparedPage) -> Result<ProbMap> {
        let (width, height) = (page.ink.width(), page.ink.height());
        let mut data = vec![0f32; width * height];
        let tallest = page.text_height.saturating_mul(4).max(1);
        for component in page.ink.label().components {
            let rect = component.rect;
            if rect.height() > tallest {
                continue;
            }
            let grow = (rect.height() as f64 * WIDEN_PER_HEIGHT).round() as usize;
            let area = Rect {
                x0: rect.x0.saturating_sub(grow),
                y0: rect.y0,
                x1: (rect.x1 + grow).min(width),
                y1: rect.y1,
            };
            for y in area.y0..area.y1 {
                data[y * width + area.x0..y * width + area.x1].fill(1.0);
            }
        }
        Ok(ProbMap {
            width,
            height,
            scale_x: 1.0,
            scale_y: 1.0,
            unclip_ratio: 0.0,
            data,
        })
    }

    fn recognize(&mut self, lines: &[LineTensor]) -> Result<Vec<ClassProbs>> {
        let classes = self.dictionary.class_count();
        let entries = classes - 2;
        Ok(lines
            .iter()
            .map(|line| {
                let steps = line.width().div_ceil(STEP_PIXELS).max(1);
                let mut probs = ClassProbs::blank(steps, classes);
                let step = |x: f64| ((x.max(0.0) as usize) / STEP_PIXELS).min(steps - 1);
                let glyphs = read_line(&line.gray());
                for (index, glyph) in glyphs.iter().enumerate() {
                    if let Some(position) = glyph.position.map(usize::from)
                        && position < entries
                    {
                        probs.set(step(glyph.x), position + 1, 0.5 + glyph.confidence / 2.0);
                    }
                    let Some(next) = glyphs.get(index + 1) else {
                        continue;
                    };
                    let advance = CELL_WIDTH as f64 * (glyph.unit + next.unit) / 2.0;
                    let cells = ((next.x - glyph.x) / advance).round() as usize;
                    if cells >= 2 {
                        let middle = (glyph.x + next.x) / 2.0;
                        probs.set(step(middle), self.dictionary.space_class(), 1.0);
                    }
                }
                probs
            })
            .collect())
    }

    fn dictionary(&self) -> &Dictionary {
        &self.dictionary
    }
}
