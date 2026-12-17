//! Streams a synthetic document through `understand_page` and
//! `NdjsonWriter` in two passes, the document summary first, and prints
//! the number of pages, records and bytes. It holds one page at a time, so
//! its peak memory shows the cost of a long document.
//!
//! Usage: `stream_records [PAGES]`, with 5000 pages by default. Measure the
//! peak memory with `/usr/bin/time -l` on macOS or `/usr/bin/time -v` on
//! Linux.

use std::io;

use weavon_core::Context;
use weavon_pages::{DocumentSummaryBuilder, GlyphRun, Page, PageBoxes, PageItem, PageNumber, Rect};
use weavon_understand::{NdjsonWriter, UnderstandOptions, understand_page};

const BODY: &str = "Each line of body text on this page holds the same words.";

fn page(number: u32) -> Option<Page> {
    let mut page = Page::new(
        PageNumber::new(number)?,
        PageBoxes::new(Rect::new(0.0, 0.0, 612.0, 792.0)?),
    );
    let mut line = |size: f32, x: f32, baseline: f32, text: &str| {
        let width = text.chars().count() as f32 * 0.5 * size;
        let bbox = Rect::new(x, baseline - 0.8 * size, x + width, baseline + 0.2 * size)?;
        let run = GlyphRun::new("Times-Roman", size, text, bbox);
        page.items.push(PageItem::GlyphRun(run));
        Some(())
    };
    line(9.0, 72.0, 40.0, "Synthetic Report")?;
    line(14.0, 72.0, 110.0, &format!("Section {number}"))?;
    for row in 0..40 {
        line(10.0, 72.0, 130.0 + 14.0 * row as f32, BODY)?;
    }
    line(9.0, 300.0, 760.0, &number.to_string())?;
    Some(page)
}

struct Counter {
    bytes: u64,
    records: u64,
}

impl io::Write for Counter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes += bytes.len() as u64;
        self.records += bytes.iter().filter(|&&byte| byte == b'\n').count() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let pages: u32 = match std::env::args().nth(1) {
        Some(count) => count.parse()?,
        None => 5000,
    };
    let mut builder = DocumentSummaryBuilder::default();
    for number in 1..=pages {
        builder.observe(&page(number).ok_or("no synthetic page")?);
    }
    let summary = builder.finish();
    let context = Context::native();
    let options = UnderstandOptions::default();
    let counter = Counter {
        bytes: 0,
        records: 0,
    };
    let mut writer = NdjsonWriter::new(counter, "synthetic.pdf")?;
    for number in 1..=pages {
        let page = page(number).ok_or("no synthetic page")?;
        let understood = understand_page(&page, Some(&summary), &options, &context)?;
        writer.write_page(&understood, None)?;
    }
    let written = writer.pages();
    let counter = writer.into_inner();
    println!(
        "pages {written} records {} bytes {}",
        counter.records, counter.bytes
    );
    Ok(())
}
