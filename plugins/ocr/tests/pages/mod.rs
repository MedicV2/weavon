#![allow(
    clippy::unwrap_used,
    reason = "a failed step stops the test or the example with a panic"
)]

use weavon_ocr::ctc::Dictionary;
use weavon_ocr::glyph::{CELL_HEIGHT, CELL_WIDTH, draw_text};
use weavon_ocr::image::{Gray, Rect};

pub(crate) fn dictionary(texts: &[&str]) -> (Dictionary, String) {
    let mut chars: Vec<char> = texts
        .iter()
        .flat_map(|t| t.chars())
        .filter(|c| *c != ' ')
        .collect();
    chars.sort_unstable();
    chars.dedup();
    let entries: String = chars.iter().map(|c| format!("{c}\n")).collect();
    (Dictionary::parse(entries.as_bytes()).unwrap(), entries)
}

pub(crate) fn pgm(page: &Gray) -> Vec<u8> {
    let mut out = format!("P5 {} {} 255\n", page.width(), page.height()).into_bytes();
    out.extend_from_slice(page.pixels());
    out
}

pub(crate) const LEFT: [&str; 3] = ["left one", "left two", "left three"];
pub(crate) const RIGHT: [&str; 3] = ["right one", "right two", "right three"];
pub(crate) const FULL: &str = "full width text under both columns";
const CELLS: [[&str; 2]; 2] = [["Region", "Total"], ["North", "1200"]];

pub(crate) fn layout_texts() -> Vec<&'static str> {
    let mut texts = vec!["Weavon OCR", FULL];
    texts.extend(LEFT);
    texts.extend(RIGHT);
    texts.extend(CELLS.iter().flatten());
    texts
}

pub(crate) fn layout_page(dictionary: &Dictionary) -> Gray {
    let unit = 4;
    let line = CELL_HEIGHT * unit;
    let mut page = Gray::new(960, 820, 255);
    let draw = |page: &mut Gray, x: usize, y: usize, unit: usize, text: &str| {
        draw_text(page, (x, y), unit, text, dictionary, 0).unwrap();
    };
    draw(&mut page, 40, 40, 6, "Weavon OCR");
    let top = 40 + CELL_HEIGHT * 6 + 2 * line;
    for (index, (left, right)) in LEFT.iter().zip(RIGHT).enumerate() {
        let y = top + index * (line + line / 2);
        draw(&mut page, 40, y, unit, left);
        draw(&mut page, 40 + 18 * CELL_WIDTH * unit, y, unit, right);
    }
    let y = top + 3 * (line + line / 2) + line;
    draw(&mut page, 40, y, unit, FULL);
    let table = y + 2 * line;
    let column = 9 * CELL_WIDTH * unit;
    let row = line + 4 * unit;
    for index in 0..=2 {
        page.fill(
            Rect {
                x0: 40,
                y0: table + index * row,
                x1: 42 + 2 * column,
                y1: table + index * row + 2,
            },
            0,
        );
        page.fill(
            Rect {
                x0: 40 + index * column,
                y0: table,
                x1: 42 + index * column,
                y1: table + 2 * row + 2,
            },
            0,
        );
    }
    for (r, cells) in CELLS.iter().enumerate() {
        for (c, text) in cells.iter().enumerate() {
            draw(
                &mut page,
                40 + c * column + 3 * unit,
                table + r * row + 2 * unit + 2,
                unit,
                text,
            );
        }
    }
    page
}

pub(crate) fn one_line_page(dictionary: &Dictionary, text: &str) -> Gray {
    let width = 80 + text.chars().count() * CELL_WIDTH * 4;
    let mut page = Gray::new(width, 160, 255);
    draw_text(&mut page, (40, 50), 4, text, dictionary, 0).unwrap();
    page
}

pub(crate) const COLOUR_LINE: &str = "colour jpeg line";

pub(crate) fn runs_page() -> Gray {
    let terminating_runs = 64;
    let makeup_multiples = 41;
    let black_makeup_stride = 7;
    let edge_shifts = [0, 1, 2, 3, -1, -2, -3, 3, -3, 2, -2, 1, -1, 0];
    let mut page = Gray::new(5400, terminating_runs + edge_shifts.len(), 255);
    for row in 0..terminating_runs {
        let white = row + terminating_runs * (row % makeup_multiples);
        let black = (terminating_runs - 1 - row)
            + terminating_runs * ((black_makeup_stride * row) % makeup_multiples);
        page.fill(
            Rect {
                x0: white,
                y0: row,
                x1: white + black,
                y1: row + 1,
            },
            0,
        );
    }
    let (mut left, mut right) = (100usize, 400usize);
    for (row, shift) in edge_shifts.into_iter().enumerate() {
        left = left.checked_add_signed(shift).unwrap();
        right = right.checked_add_signed(-shift).unwrap();
        let y0 = terminating_runs + row;
        page.fill(
            Rect {
                x0: left,
                y0,
                x1: right,
                y1: y0 + 1,
            },
            0,
        );
    }
    page
}
