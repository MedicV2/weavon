//! The self-test: a page of reference glyphs in the five scripts, with a
//! heading and a ruled table, read back through the full pipeline with the
//! reference backend. A pack install runs it to prove that the program
//! works on the machine.

use weavon_ast::{Block, Inline};

use crate::backend::ReferenceBackend;
use crate::ctc::Dictionary;
use crate::error::{Failure, Result};
use crate::glyph::{CELL_HEIGHT, CELL_WIDTH, draw_text};
use crate::image::{Gray, Rect};
use crate::read_page;

const HEADING: &str = "Weavon OCR";

const PARAGRAPHS: [&str; 5] = [
    "Offline text 2026",
    "中文识别测试",
    "中文識別測試",
    "日本語の文字",
    "한국어 문장 인식",
];

const CELLS: [[&str; 2]; 2] = [["Region", "Total"], ["North", "1200"]];

/// Returns the dictionary of the self-test page.
///
/// # Errors
///
/// [`Failure::Backend`] when the characters of the page do not make a
/// valid dictionary.
pub fn dictionary() -> Result<Dictionary> {
    let mut chars: Vec<char> = std::iter::once(HEADING)
        .chain(PARAGRAPHS)
        .chain(CELLS.iter().flatten().copied())
        .flat_map(str::chars)
        .filter(|ch| *ch != ' ')
        .collect();
    chars.sort_unstable();
    chars.dedup();
    let entries: String = chars.iter().map(|ch| format!("{ch}\n")).collect();
    Dictionary::parse(entries.as_bytes()).map_err(Failure::Backend)
}

/// Returns the self-test page, drawn with `dictionary`, as a binary PGM
/// image.
pub fn page(dictionary: &Dictionary) -> Vec<u8> {
    let unit = 4;
    let line = CELL_HEIGHT * unit;
    let mut canvas = Gray::new(800, 900, 255);
    let mut y = 40;
    let draw = |canvas: &mut Gray, x: usize, y: usize, unit: usize, text: &str| {
        let _ = draw_text(canvas, (x, y), unit, text, dictionary, 0);
    };
    draw(&mut canvas, 40, y, 6, HEADING);
    y += CELL_HEIGHT * 6 + 2 * line;
    for paragraph in PARAGRAPHS {
        draw(&mut canvas, 40, y, unit, paragraph);
        y += 2 * line;
    }
    let (left, column) = (40, 8 * CELL_WIDTH * unit);
    let row = line + 4 * unit;
    for index in 0..=CELLS.len() {
        canvas.fill(
            Rect {
                x0: left,
                y0: y + index * row,
                x1: left + 2 * column + 2,
                y1: y + index * row + 2,
            },
            0,
        );
    }
    for index in 0..=2 {
        canvas.fill(
            Rect {
                x0: left + index * column,
                y0: y,
                x1: left + index * column + 2,
                y1: y + CELLS.len() * row + 2,
            },
            0,
        );
    }
    for (r, cells) in CELLS.iter().enumerate() {
        for (c, text) in cells.iter().enumerate() {
            draw(
                &mut canvas,
                left + c * column + 3 * unit,
                y + r * row + 2 * unit + 2,
                unit,
                text,
            );
        }
    }
    let mut out = format!("P5 {} {} 255\n", canvas.width(), canvas.height()).into_bytes();
    out.extend_from_slice(canvas.pixels());
    out
}

/// Reads the self-test page and compares the text of each block.
///
/// # Errors
///
/// [`Failure::Backend`] that names the first block that differs.
pub fn run() -> Result<String> {
    let dictionary = dictionary()?;
    let document = read_page(
        &page(&dictionary),
        1,
        &mut ReferenceBackend::new(dictionary),
    )?;
    let mut found: Vec<String> = Vec::new();
    weavon_ast::walk::query_blocks(&document.blocks, |block| match block {
        Block::Header(header) => found.push(text(&header.2)),
        Block::Para(inlines) | Block::Plain(inlines) => found.push(text(inlines)),
        _ => {}
    });
    let expected: Vec<String> = std::iter::once(HEADING)
        .chain(PARAGRAPHS)
        .chain(CELLS.iter().flatten().copied())
        .map(str::to_owned)
        .collect();
    if found == expected {
        Ok(format!(
            "self-test: read {} blocks of 5 scripts with no error.",
            expected.len()
        ))
    } else {
        Err(Failure::Backend(format!(
            "The self-test read {found:?}, not {expected:?}."
        )))
    }
}

/// Returns the text of `inlines`, with one space for each break.
pub fn text(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|inline| match inline {
            Inline::Str(text) => text.as_str(),
            Inline::Space | Inline::SoftBreak | Inline::LineBreak => " ",
            _ => "",
        })
        .collect()
}
