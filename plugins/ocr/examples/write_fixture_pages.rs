//! Writes the source pages of the JPEG and CCITT Group 4 fixtures to the
//! folder that its argument names.

use std::fs;
use std::io;
use std::path::PathBuf;

use weavon_ocr::image::Gray;

#[path = "../tests/pages/mod.rs"]
mod pages;

use pages::{COLOUR_LINE, dictionary, layout_page, layout_texts, one_line_page, pgm, runs_page};

fn pbm(page: &Gray) -> Vec<u8> {
    let mut out = format!("P4 {} {}\n", page.width(), page.height()).into_bytes();
    for row in page.pixels().chunks(page.width()) {
        out.extend(row.chunks(8).map(|pixels| {
            pixels.iter().enumerate().fold(0u8, |byte, (i, &value)| {
                byte | (u8::from(value < 128) << (7 - i))
            })
        }));
    }
    out
}

fn tinted_ppm(page: &Gray) -> Vec<u8> {
    let mut out = format!("P6 {} {} 255\n", page.width(), page.height()).into_bytes();
    for &value in page.pixels() {
        out.extend_from_slice(if value < 128 {
            &[20, 30, 90]
        } else {
            &[250, 240, 200]
        });
    }
    out
}

fn main() -> io::Result<()> {
    let Some(folder) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: write_fixture_pages FOLDER");
        std::process::exit(2);
    };
    let (layout_dictionary, _) = dictionary(&layout_texts());
    let layout = layout_page(&layout_dictionary);
    let (line_dictionary, _) = dictionary(&[COLOUR_LINE]);
    let line = one_line_page(&line_dictionary, COLOUR_LINE);
    fs::write(folder.join("layout.pgm"), pgm(&layout))?;
    fs::write(folder.join("layout.pbm"), pbm(&layout))?;
    fs::write(folder.join("line.ppm"), tinted_ppm(&line))?;
    fs::write(folder.join("runs.pbm"), pbm(&runs_page()))?;
    Ok(())
}
