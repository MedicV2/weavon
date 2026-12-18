//! The offline OCR program of the Weavon OCR pack.
//!
//! The program reads scanned pages and writes Pandoc JSON.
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
    recognize(preprocess::prepare(&decode::decode(input, page)?), backend)
}

/// Reads a scanned PDF or a sequence of pages with little-endian u32 byte counts.
/// Calls `send` once for each page in input order.
///
/// # Errors
///
/// Returns the first frame, page or output error.
pub fn read_batch(
    input: &[u8],
    backend: &mut dyn OcrBackend,
    mut send: impl FnMut(Pandoc) -> Result<()>,
) -> Result<()> {
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        let producer = scope.spawn(move || {
            batch_images(input, |image| {
                tx.send(preprocess::prepare(&image))
                    .map_err(|_| Failure::Backend("The batch stopped.".to_owned()))
            })
        });
        for page in rx {
            send(recognize(page, backend)?)?;
        }
        producer
            .join()
            .map_err(|_| Failure::Input("The page decoder stopped.".to_owned()))?
    })
}

fn batch_images(mut input: &[u8], mut send: impl FnMut(image::Gray) -> Result<()>) -> Result<()> {
    if input.starts_with(b"%PDF-") {
        return decode::pdf::images(input, send);
    }
    loop {
        let truncated = || Failure::Input("The batch has an incomplete page.".to_owned());
        let (length, rest) = input.split_first_chunk::<4>().ok_or_else(truncated)?;
        let size = u32::from_le_bytes(*length) as usize;
        if size > 256 << 20 {
            return Err(Failure::Limit("The batch page exceeds 256 MiB.".to_owned()));
        }
        let (page, rest) = rest.split_at_checked(size).ok_or_else(truncated)?;
        send(decode::decode(page, 1)?)?;
        if rest.is_empty() {
            return Ok(());
        }
        input = rest;
    }
}

fn recognize(prepared: preprocess::PreparedPage, backend: &mut dyn OcrBackend) -> Result<Pandoc> {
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
