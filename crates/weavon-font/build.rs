//! Writes the bidi data of `unicode-bidi` as two compact tables for `src/bidi.rs`.

#[path = "src/bidi/classes.rs"]
mod classes;

use std::fmt::Write as _;
use std::{env, fs, io, path::PathBuf};

use unicode_bidi::{BidiDataSource, HardcodedBidiData};

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/bidi/classes.rs");
    let (mut runs, mut brackets) = (String::new(), String::new());
    let (mut run_count, mut bracket_count, mut last) = (0, 0, None);
    for c in (0..=u32::from(char::MAX)).filter_map(char::from_u32) {
        let code = u32::from(c);
        let class = HardcodedBidiData.bidi_class(c);
        let number = classes::BY_NUMBER
            .iter()
            .position(|&known| known == class)
            .and_then(|number| u32::try_from(number).ok())
            .ok_or_else(|| {
                io::Error::other(format!("U+{code:04X} has a bidi class with no number"))
            })?;
        if last != Some(number) {
            let run = (code << classes::NUMBER_BITS) | number;
            writeln!(runs, "    {run:#010X},").map_err(io::Error::other)?;
            run_count += 1;
            last = Some(number);
        }
        if let Some(bracket) = HardcodedBidiData.bidi_matched_opening_bracket(c) {
            let (opening, is_open) = (bracket.opening, bracket.is_open);
            writeln!(brackets, "    ({c:?}, {opening:?}, {is_open}),").map_err(io::Error::other)?;
            bracket_count += 1;
        }
    }
    let out = PathBuf::from(
        env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("OUT_DIR is missing"))?,
    );
    fs::write(
        out.join("bidi.rs"),
        format!(
            "static RUNS: [u32; {run_count}] = [\n{runs}];\n\
             static BRACKETS: [(char, char, bool); {bracket_count}] = [\n{brackets}];\n"
        ),
    )
}
