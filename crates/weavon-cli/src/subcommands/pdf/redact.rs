use std::path::Path;

use weavon::byte_source::{ByteSource, SliceSource};
use weavon::{Error, Result};
use weavon_cos::{LeakPlace, ObjRef, Rect, RedactTarget, RedactionReport, verify_redaction};

use super::MAX_BYTES;
use super::edit::{limits, pdf, read};
use super::flags::{Flags, usage};

pub(super) fn targets<'a>(flags: &Flags<'a>) -> Result<(Vec<RedactTarget>, Vec<&'a str>)> {
    let terms: Vec<&str> = flags.all("--term").collect();
    let mut targets: Vec<RedactTarget> = terms
        .iter()
        .map(|text| RedactTarget::Text {
            text: (*text).into(),
            ignore_case: true,
        })
        .collect();
    for rect in flags.all("--rect") {
        targets.push(region(rect).ok_or_else(|| {
            Error::Option(format!("Give --rect as PAGE:LEFT,BOTTOM,RIGHT,TOP, not {rect}.").into())
        })?);
    }
    if targets.is_empty() {
        return Err(usage());
    }
    Ok((targets, terms))
}

fn region(text: &str) -> Option<RedactTarget> {
    let (page, coords) = text.split_once(':')?;
    let numbers = coords
        .split(',')
        .map(|n| n.trim().parse::<f64>().ok())
        .collect::<Option<Vec<_>>>()?;
    let [x0, y0, x1, y1] = numbers[..] else {
        return None;
    };
    Some(RedactTarget::Region {
        page: page.trim().parse().ok()?,
        rect: Rect::new(x0, y0, x1, y1)?,
    })
}

pub(super) fn check(args: &[String]) -> Result<i32> {
    let flags = Flags::parse(args, &["--term"])?;
    let [file] = flags.files[..] else {
        return Err(usage());
    };
    let terms: Vec<&str> = flags.all("--term").collect();
    if terms.is_empty() {
        return Err(usage());
    }
    let source = SliceSource(read(Path::new(file), MAX_BYTES)?);
    if let Some(lines) = findings(&source, &terms)? {
        let text = format!("The file did not pass the redaction check.\n{lines}");
        return Err(Error::App(text.into()));
    }
    crate::write_stdout(b"The file holds no term and each object was checked.\n")?;
    Ok(0)
}

pub(super) fn findings(source: &dyn ByteSource, terms: &[&str]) -> Result<Option<String>> {
    let report = verify_redaction(source, terms, limits(false)).map_err(pdf)?;
    if report.clean && report.unchecked.is_empty() {
        return Ok(None);
    }
    Ok(Some(lines_by_term_number(&report)))
}

fn lines_by_term_number(report: &RedactionReport) -> String {
    let object = |r: &ObjRef| format!("{} {}", r.num, r.generation);
    let mut lines: Vec<String> = report
        .leaks
        .iter()
        .map(|leak| {
            let term = leak.pattern + 1;
            match leak.place {
                LeakPlace::PageText { page } => {
                    format!("Term {term} remains in the text of page {page}.")
                }
                LeakPlace::Bytes { offset } => {
                    format!("Term {term} remains at byte offset {offset}.")
                }
                LeakPlace::Object(r) => {
                    format!("Term {term} remains in a string of object {}.", object(&r))
                }
                LeakPlace::Stream(r) => {
                    format!("Term {term} remains in the data of stream {}.", object(&r))
                }
                _ => format!("Term {term} remains in the file."),
            }
        })
        .collect();
    lines.extend(
        report
            .unchecked
            .iter()
            .map(|r| format!("Object {} could not be checked.", object(r))),
    );
    if lines.is_empty() {
        lines.push("The check did not finish.".into());
    }
    lines.join("\n")
}
