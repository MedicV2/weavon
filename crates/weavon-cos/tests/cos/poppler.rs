use std::io::{ErrorKind, Write};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

fn is_poppler(tool: &str) -> bool {
    static PDFTOTEXT: OnceLock<bool> = OnceLock::new();
    static PDFINFO: OnceLock<bool> = OnceLock::new();
    let cell = match tool {
        "pdftotext" => &PDFTOTEXT,
        "pdfinfo" => &PDFINFO,
        _ => unreachable!("{tool} is not a Poppler tool of the checks"),
    };
    *cell.get_or_init(|| {
        Command::new(tool)
            .arg("-v")
            .output()
            .is_ok_and(|output| names_poppler(&output.stdout) || names_poppler(&output.stderr))
    })
}

fn names_poppler(version: &[u8]) -> bool {
    String::from_utf8_lossy(version)
        .to_ascii_lowercase()
        .contains("poppler")
}

pub(crate) fn run(tool: &str, args: &[&str], pdf: &[u8]) -> Option<String> {
    if !is_poppler(tool) {
        return None;
    }
    let mut child = Command::new(tool)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    if let Err(error) = child.stdin.take().unwrap().write_all(pdf) {
        assert_eq!(error.kind(), ErrorKind::BrokenPipe, "{tool}: {error}");
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{tool} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{tool} found an error: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(crate) fn pdftotext(pdf: &[u8]) -> Option<String> {
    run("pdftotext", &["-", "-"], pdf).or_else(|| {
        eprintln!(
            "the pdftotext of Poppler is not installed, so the check of the text does not run"
        );
        None
    })
}

pub(crate) fn pdfinfo_pages(pdf: &[u8]) -> Option<usize> {
    let info = run("pdfinfo", &["-"], pdf)?;
    info.lines()
        .find_map(|line| line.strip_prefix("Pages:"))
        .and_then(|count| count.trim().parse().ok())
}

/// A word that `pdftotext -bbox` finds, in the coordinates of the page as a
/// viewer shows it, from the top-left corner. The `<page>` element of the
/// output has the size before the `/Rotate` of the page, so the word does
/// not take it.
#[derive(Debug)]
pub(crate) struct Word {
    pub(crate) text: String,
    pub(crate) x_min: f64,
    pub(crate) y_min: f64,
    pub(crate) x_max: f64,
    pub(crate) y_max: f64,
}

pub(crate) fn words(pdf: &[u8]) -> Option<Vec<Word>> {
    let html = run("pdftotext", &["-bbox", "-", "-"], pdf)?;
    let attribute = |line: &str, name: &str| -> f64 {
        let start = line.find(&format!("{name}=\"")).unwrap() + name.len() + 2;
        let end = start + line[start..].find('"').unwrap();
        line[start..end].parse().unwrap()
    };
    let mut out = Vec::new();
    for line in html.lines().map(str::trim) {
        if line.starts_with("<word ") {
            let text_start = line.find('>').unwrap() + 1;
            let text_end = line.rfind("</word>").unwrap();
            out.push(Word {
                text: line[text_start..text_end].to_owned(),
                x_min: attribute(line, "xMin"),
                y_min: attribute(line, "yMin"),
                x_max: attribute(line, "xMax"),
                y_max: attribute(line, "yMax"),
            });
        }
    }
    Some(out)
}

#[test]
fn the_version_of_poppler_names_poppler_and_the_version_of_xpdf_does_not() {
    assert!(names_poppler(
        b"pdftotext version 26.08.0\n\
          Copyright 2005-2026 The Poppler Developers - http://poppler.freedesktop.org\n\
          Copyright 1996-2011, 2022 Glyph & Cog, LLC\n"
    ));
    assert!(!names_poppler(
        b"pdftotext version 4.06 [www.xpdfreader.com]\n\
          Copyright 1996-2025 Glyph & Cog, LLC\n"
    ));
}
