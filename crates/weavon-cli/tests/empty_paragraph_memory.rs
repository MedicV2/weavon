//! The peak memory of `weavon` for a DOCX file of many empty paragraphs.
//!
//! Each test file is a separate program, so the peak of the children of this
//! program is the peak of the one conversion.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "a failed program start or package build stops the test"
)]

mod child_stdin;

use std::process::{Command, Stdio};

use nix::sys::resource::{UsageWho, getrusage};
use weavon_archive::zip::ArchiveWriter;

const PARAGRAPHS: usize = 2_000_000;
const PEAK_LIMIT: u64 = 160 << 20;

fn docx(body: &str) -> Vec<u8> {
    let mut zip = ArchiveWriter::new();
    let parts = [
        (
            "[Content_Types].xml",
            r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#.to_string(),
        ),
        (
            "_rels/.rels",
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.to_string(),
        ),
        (
            "word/document.xml",
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#
            ),
        ),
    ];
    for (name, text) in parts {
        zip.write_stored(name, text.as_bytes()).unwrap();
    }
    zip.finish().unwrap()
}

fn peak_of_children() -> u64 {
    let usage = getrusage(UsageWho::RUSAGE_CHILDREN).expect("usage of the children");
    let max_rss = u64::try_from(usage.max_rss()).unwrap_or(0);
    if cfg!(target_vendor = "apple") {
        max_rss
    } else {
        max_rss * 1024
    }
}

fn convert(package: &[u8]) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_weavon"))
        .args(["-f", "docx", "-t", "native"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child_stdin::write(child.stdin.take().unwrap(), package);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn empty_paragraphs_take_no_memory_of_their_own() {
    let list_item = r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item</w:t></w:r></w:p>"#;
    for first in ["<w:p><w:r><w:t>Text</w:t></w:r></w:p>", list_item] {
        let body = |count| {
            format!(
                "{first}{}<w:p><w:r><w:t>End</w:t></w:r></w:p>",
                "<w:p/>".repeat(count)
            )
        };
        assert_eq!(convert(&docx(&body(PARAGRAPHS))), convert(&docx(&body(2))));
    }
    let peak = peak_of_children();
    assert!(peak < PEAK_LIMIT, "peak {} MiB", peak >> 20);
}
