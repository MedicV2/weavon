//! The reference code glyphs: a synthetic script that the reference backend
//! reads with no model. `plugins/ocr/README.md` gives the same rules, and
//! `tools/bench/ocr/bench_ocr.py` draws pages with them.
//!
//! Each character is one cell of 6 columns and 12 rows, and one square of
//! this grid is one unit. Column 0 is a bar of the full height. Data bit `b` fills the rectangle at unit column
//! `1 + b / 5` and unit rows `1 + 2 (b % 5)` to `3 + 2 (b % 5)`. Column 5 is
//! empty. Bits 0 to 15 are the position of the character in the
//! dictionary, and bits 16 to 19 are a check nibble. A space is one empty
//! cell.

use crate::bitmap::Bitmap;
use crate::ctc::Dictionary;
use crate::image::{Gray, Rect};
use crate::preprocess::otsu;

/// The width of a cell, in units.
pub const CELL_WIDTH: usize = 6;

/// The height of a cell, in units.
pub const CELL_HEIGHT: usize = 12;

const BITS: usize = 20;

/// Returns the 20-bit code word of a dictionary position.
pub fn code_word(position: u16) -> u32 {
    let p = u32::from(position);
    let check = (p ^ (p >> 4) ^ (p >> 8) ^ (p >> 12) ^ 0xA) & 0xF;
    p | check << 16
}

/// Returns the dictionary position of a code word, or `None` when its check
/// nibble is wrong.
pub fn position(code: u32) -> Option<u16> {
    let position = (code & 0xFFFF) as u16;
    (code_word(position) == code).then_some(position)
}

fn bit_cell(bit: usize) -> (usize, usize) {
    (1 + bit / 5, 1 + 2 * (bit % 5))
}

/// Draws `text` with its top-left corner at `(x, y)`, with `unit` pixels
/// for each unit, in the gray level `ink`. Returns the column after the
/// last cell.
///
/// # Errors
///
/// The first character that is not in `dictionary` and is not a space.
pub fn draw_text(
    canvas: &mut Gray,
    (mut x, y): (usize, usize),
    unit: usize,
    text: &str,
    dictionary: &Dictionary,
    ink: u8,
) -> Result<usize, char> {
    for ch in text.chars() {
        if ch != ' ' {
            let position = dictionary
                .position(ch)
                .and_then(|p| u16::try_from(p).ok())
                .ok_or(ch)?;
            let code = code_word(position);
            let rect = |ux: usize, uy: usize, uh: usize| Rect {
                x0: x + ux * unit,
                y0: y + uy * unit,
                x1: x + (ux + 1) * unit,
                y1: y + (uy + uh) * unit,
            };
            canvas.fill(rect(0, 0, CELL_HEIGHT), ink);
            for bit in (0..BITS).filter(|bit| code >> bit & 1 == 1) {
                let (ux, uy) = bit_cell(bit);
                canvas.fill(rect(ux, uy, 2), ink);
            }
        }
        x += CELL_WIDTH * unit;
    }
    Ok(x)
}

/// One glyph that [`read_line`] found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReadGlyph {
    /// The left edge of the bar, in pixels.
    pub x: f64,
    /// The unit, in pixels.
    pub unit: f64,
    /// The dictionary position, or `None` when the check nibble failed.
    pub position: Option<u16>,
    /// How clear the bits were: 1 when each sampled bit was all ink or all
    /// paper, near 0 when one bit was half ink.
    pub confidence: f32,
}

/// Reads the glyphs of one text line, from left to right.
///
/// A bar is a column of a tall component whose ink covers at least nine
/// tenths of the height of the component. A data column leaves the top unit
/// and the bottom unit of the cell empty, so it never passes as a bar.
pub fn read_line(line: &Gray) -> Vec<ReadGlyph> {
    let (min, max) = line
        .pixels()
        .iter()
        .fold((255u8, 0u8), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    if max.saturating_sub(min) < 32 {
        return Vec::new();
    }
    let level = otsu(line);
    let mut ink = Bitmap::new(line.width(), line.height());
    for y in 0..line.height() {
        for x in 0..line.width() {
            ink.set(x, y, line.get(x, y) <= level);
        }
    }
    let labels = ink.label();
    let tallest = labels
        .components
        .iter()
        .map(|c| c.rect.height())
        .max()
        .unwrap_or(0);
    let mut tall_heights: Vec<usize> = labels
        .components
        .iter()
        .map(|c| c.rect.height())
        .filter(|&h| h * 10 >= tallest * 6)
        .collect();
    tall_heights.sort_unstable();
    let Some(&reference) = tall_heights.get(tall_heights.len() / 2) else {
        return Vec::new();
    };
    let mut bars: Vec<(usize, usize, usize, usize)> = Vec::new();
    for (index, component) in labels.components.iter().enumerate() {
        let rect = component.rect;
        if rect.height() * 100 < reference * 92 {
            continue;
        }
        let mut run: Option<(usize, usize, usize)> = None;
        for x in rect.x0..=rect.x1 {
            let column = (x < rect.x1).then(|| {
                let rows: Vec<usize> = (rect.y0..rect.y1)
                    .filter(|&y| labels.at(x, y) == Some(index))
                    .collect();
                (rows.len(), rows.first().copied(), rows.last().copied())
            });
            match (column, run) {
                (Some((count, Some(top), Some(bottom))), _) if count * 10 >= rect.height() * 9 => {
                    run = Some(match run {
                        Some((first, t, b)) => (first, t.min(top), b.max(bottom)),
                        None => (x, top, bottom),
                    });
                }
                (_, Some((first, top, bottom))) => {
                    bars.push((first, x, top, bottom));
                    run = None;
                }
                _ => {}
            }
        }
    }
    bars.sort_unstable();
    bars.iter()
        .map(|&(x0, x1, top, bottom)| {
            let unit = (bottom + 1 - top) as f64 / CELL_HEIGHT as f64;
            let left = (x0 + x1) as f64 / 2.0 - unit / 2.0;
            let mut code = 0u32;
            let mut confidence = 1f32;
            for bit in 0..BITS {
                let (ux, uy) = bit_cell(bit);
                let fraction = ink_fraction(
                    &ink,
                    left + (ux as f64 + 0.25) * unit,
                    left + (ux as f64 + 0.75) * unit,
                    top as f64 + (uy as f64 + 0.3) * unit,
                    top as f64 + (uy as f64 + 1.7) * unit,
                );
                if fraction >= 0.5 {
                    code |= 1 << bit;
                }
                confidence = confidence.min(((fraction - 0.5).abs() * 2.0) as f32);
            }
            ReadGlyph {
                x: left,
                unit,
                position: position(code),
                confidence,
            }
        })
        .collect()
}

fn ink_fraction(ink: &Bitmap, x0: f64, x1: f64, y0: f64, y1: f64) -> f64 {
    let clamp_x = |v: f64| (v.round().max(0.0) as usize).min(ink.width());
    let clamp_y = |v: f64| (v.round().max(0.0) as usize).min(ink.height());
    let (x0, x1, y0, y1) = (clamp_x(x0), clamp_x(x1), clamp_y(y0), clamp_y(y1));
    let (x1, y1) = (
        x1.max(x0 + 1).min(ink.width()),
        y1.max(y0 + 1).min(ink.height()),
    );
    let mut count = 0usize;
    let mut total = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            total += 1;
            count += usize::from(ink.get(x, y));
        }
    }
    if total == 0 {
        0.0
    } else {
        count as f64 / total as f64
    }
}

#[cfg(test)]
mod tests {
    use super::{CELL_HEIGHT, CELL_WIDTH, code_word, draw_text, position, read_line};
    use crate::ctc::Dictionary;
    use crate::image::Gray;

    #[test]
    fn a_code_word_round_trips_and_one_flipped_bit_fails_its_check() {
        for p in [0u16, 1, 0x1234, 0xFFFF] {
            let code = code_word(p);
            assert_eq!(position(code), Some(p));
            for bit in 0..20 {
                assert_eq!(position(code ^ 1 << bit), None, "{p} {bit}");
            }
        }
    }

    #[test]
    fn the_cell_of_one_bit_follows_the_documented_rule() {
        let dictionary = Dictionary::parse(b"a\n").unwrap();
        let unit = 3;
        let mut canvas = Gray::new(CELL_WIDTH * unit, CELL_HEIGHT * unit, 255);
        draw_text(&mut canvas, (0, 0), unit, "a", &dictionary, 0).unwrap();
        let code = 0xA << 16;
        for bit in 0..20 {
            let (column, row) = (1 + bit / 5, 1 + 2 * (bit % 5));
            let pixel = canvas.get(column * unit + 1, row * unit + unit);
            assert_eq!(pixel == 0, code >> bit & 1 == 1, "bit {bit}");
        }
        for y in 0..CELL_HEIGHT * unit {
            assert_eq!(canvas.get(1, y), 0);
            assert_eq!(canvas.get(5 * unit + 1, y), 255);
        }
    }

    #[test]
    fn a_drawn_line_reads_back_with_its_positions_and_space() {
        let entries: String = "abcdefghij".chars().map(|c| format!("{c}\n")).collect();
        let dictionary = Dictionary::parse(entries.as_bytes()).unwrap();
        let mut canvas = Gray::new(300, 60, 255);
        draw_text(&mut canvas, (8, 6), 4, "jab ij", &dictionary, 0).unwrap();
        let glyphs = read_line(&canvas);
        let positions: Vec<Option<u16>> = glyphs.iter().map(|g| g.position).collect();
        assert_eq!(
            positions,
            [Some(9), Some(0), Some(1), Some(8), Some(9)],
            "{glyphs:?}"
        );
        assert!((glyphs[0].unit - 4.0).abs() < 0.2);
        assert!((glyphs[3].x - glyphs[2].x - 48.0).abs() < 1.0);
    }
}
