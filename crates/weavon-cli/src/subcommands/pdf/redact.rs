use std::path::Path;

use weavon::byte_source::{ByteSource, SliceSource};
use weavon::{Error, Result};
use weavon_cos::{
    CosError, LeakPlace, ObjRef, Rect, RedactTarget, RedactionReport, verify_redaction,
};

use super::MAX_BYTES;
use super::edit::{failed, limits, read};
use super::flags::{Flags, usage};

pub(super) fn targets(flags: &Flags<'_>) -> Result<Vec<RedactTarget>> {
    let mut targets: Vec<RedactTarget> = flags
        .all("--term")
        .map(|text| RedactTarget::Text {
            text: text.into(),
            ignore_case: true,
        })
        .collect();
    for rect in flags.all("--rect") {
        targets.push(region(rect).ok_or_else(|| {
            Error::Option(
                weavon::ast::join_text!(
                    "Give --rect as PAGE:LEFT,BOTTOM,RIGHT,TOP, not ",
                    rect,
                    "."
                )
                .into(),
            )
        })?);
    }
    if targets.is_empty() {
        return Err(usage());
    }
    Ok(targets)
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
    let flags = Flags::parse(args, &["--term", "--rect"])?;
    let [file] = flags.files[..] else {
        return Err(usage());
    };
    let targets = targets(&flags)?;
    let source = SliceSource(read(Path::new(file), MAX_BYTES)?);
    let report = findings(&source, &targets)
        .map_err(|e| failed(format_args!("cannot check {file} because {e}")))?;
    if let Some(lines) = report {
        let text = weavon::ast::join_text!("The file did not pass the redaction check.\n", lines);
        return Err(Error::App(text.into()));
    }
    if targets
        .iter()
        .any(|target| matches!(target, RedactTarget::Text { .. }))
    {
        crate::write_stdout(
            b"The specified terms were not found in file bytes, object strings, decoded streams or page text.\n",
        )?;
    }
    if targets
        .iter()
        .any(|target| matches!(target, RedactTarget::Region { .. }))
    {
        crate::write_stdout(
            b"No glyph, image, shading or annotation overlaps the specified page rectangles.\n",
        )?;
    }
    Ok(0)
}

pub(super) fn findings(
    source: &dyn ByteSource,
    targets: &[RedactTarget],
) -> std::result::Result<Option<String>, CosError> {
    let report = verify_redaction(source, targets, limits(false))?;
    if report.clean && report.unchecked.is_empty() {
        return Ok(None);
    }
    Ok(Some(lines_by_number(&report, targets)))
}

fn lines_by_number(report: &RedactionReport, targets: &[RedactTarget]) -> String {
    let object = |r: &ObjRef| weavon::ast::join_text!(r.num, " ", r.generation);
    let number = |index: usize| {
        let kind = std::mem::discriminant(&targets[index]);
        targets[..=index]
            .iter()
            .filter(|target| std::mem::discriminant(*target) == kind)
            .count()
    };
    let mut lines: Vec<String> = report
        .leaks
        .iter()
        .map(|leak| {
            let n = number(leak.target);
            match leak.place {
                LeakPlace::Area { page } => {
                    weavon::ast::join_text!("Area ", n, " of page ", page, " still holds content.")
                }
                LeakPlace::PageText { page } => {
                    weavon::ast::join_text!("Term ", n, " remains in the text of page ", page, ".")
                }
                LeakPlace::Bytes { offset } => {
                    weavon::ast::join_text!("Term ", n, " remains at byte offset ", offset, ".")
                }
                LeakPlace::Object(r) => {
                    format!("Term {n} remains in a string of object {}.", object(&r))
                }
                LeakPlace::Stream(r) => {
                    format!("Term {n} remains in the data of stream {}.", object(&r))
                }
                _ => weavon::ast::join_text!("Term ", n, " remains in the file."),
            }
        })
        .collect();
    lines.extend(
        report
            .unchecked
            .iter()
            .map(|r| weavon::ast::join_text!("Object ", object(r), " could not be checked.")),
    );
    if lines.is_empty() {
        lines.push("The check did not finish.".into());
    }
    lines.join("\n")
}
