//! The offline OCR program of the Weavon OCR pack.
//!
//! `weavon extract --ocr` starts the program once for each scanned page. The
//! program reads a one-page PDF file (or a PNG, JPEG or PNM image) on standard
//! input and writes the page as Pandoc JSON on standard output. The run has
//! these steps:
//!
//! 1. [`decode`] reads the page image.
//! 2. [`preprocess`] thresholds it, removes the skew, the specks, the scan
//!    borders and the ruling lines, and crops it to the content.
//! 3. The [`backend::OcrBackend`] gives the text probability map, and
//!    [`detect`] turns it into text boxes.
//! 4. Each box becomes a [`tensor::LineTensor`], the backend gives its class
//!    probabilities, and [`ctc`] decodes the text.
//! 5. [`layout`] orders the text into headings, paragraphs and tables, and
//!    [`emit`] writes the Pandoc document.

pub mod backend;
pub mod bitmap;
pub mod ctc;
pub mod decode;
pub mod detect;
pub mod emit;
pub mod error;
pub mod glyph;
pub mod image;
pub mod layout;
pub mod onnx;
pub mod pack;
pub mod preprocess;
pub mod selftest;
pub mod tensor;

use weavon_ast::Pandoc;

use crate::backend::OcrBackend;
use crate::error::{Failure, Result};
use crate::layout::Segment;
use crate::tensor::LineTensor;

/// Reads page `page` (1-based) of `input` with `backend` and returns the
/// Pandoc document of the page.
///
/// # Errors
///
/// The [`Failure`] of the first step that failed.
pub fn read_page(input: &[u8], page: usize, backend: &mut dyn OcrBackend) -> Result<Pandoc> {
    let image = decode::decode(input, page)?;
    let prepared = preprocess::prepare(&image);
    let map = backend.detect(&prepared)?;
    let boxes = detect::text_boxes(&map, prepared.gray.width(), prepared.gray.height());
    let lines: Vec<LineTensor> = boxes
        .iter()
        .map(|text_box| LineTensor::from_crop(&prepared.gray.crop(text_box.rect)))
        .collect();
    let probs = backend.recognize(&lines)?;
    if probs.len() != lines.len() {
        return Err(Failure::Backend(format!(
            "The backend gave {} results for {} lines.",
            probs.len(),
            lines.len()
        )));
    }
    let mut segments = Vec::new();
    for (text_box, probs) in boxes.iter().zip(&probs) {
        let decoded = ctc::greedy_decode(probs, backend.dictionary())?;
        let text = decoded
            .text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if !text.is_empty() {
            segments.push(Segment {
                rect: text_box.rect,
                text,
                confidence: decoded.confidence,
            });
        }
    }
    let blocks = layout::layout(segments, &prepared.grids);
    Ok(emit::document(&blocks, prepared.origin, prepared.scale))
}
