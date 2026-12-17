//! Writes a large text PDF, or reads the pages of a PDF one at a time.
//!
//! ```text
//! cargo run --release -p weavon-pdf --example pdf_stream -- write PAGES OUT.pdf
//! cargo run --release -p weavon-pdf --example pdf_stream -- typeset PAGES OUT.pdf
//! cargo run --release -p weavon-pdf --example pdf_stream -- read IN.pdf [RANGES]
//! ```
//!
//! `write` makes a PDF with headings, paragraphs, a ruled table and a page
//! number on each page. `typeset` makes a PDF with the same parts on each
//! page through the embedded PDF engine, with embedded fonts. `read`
//! streams the pages of the file with `stream_pdf_pages`, or only the pages
//! of `RANGES` such as `1,500,1999-2000`. It prints one line for each page
//! and a last line with the totals. Run `read` under `/usr/bin/time -l` to
//! see its peak memory.

use std::io::Write as _;
use std::process::ExitCode;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use weavon_pages::{PageItem, PageNumber};

const WORDS: &[&str] = &[
    "page",
    "stream",
    "reader",
    "memory",
    "table",
    "column",
    "value",
    "source",
    "offset",
    "object",
    "content",
    "font",
    "glyph",
    "line",
    "paragraph",
    "heading",
    "section",
    "record",
    "budget",
    "limit",
    "bounded",
    "window",
    "cache",
    "decode",
    "filter",
    "result",
    "order",
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["write", pages, path] => write(pages, path),
        ["typeset", pages, path] => typeset(pages, path),
        ["read", path] => read(path, None),
        ["read", path, ranges] => read(path, Some(ranges)),
        _ => Err(
            "usage: pdf_stream write PAGES OUT.pdf | typeset PAGES OUT.pdf | read IN.pdf [RANGES]"
                .into(),
        ),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pdf_stream: {error}");
            ExitCode::FAILURE
        }
    }
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn read(path: &str, ranges: Option<&str>) -> Result<()> {
    let context = weavon_core::Context::pure();
    let source = weavon_core::byte_source::FileByteSource::open(std::path::Path::new(path))?;
    let mut pages = weavon_pdf::stream_pdf_pages(&source, &context)?;
    if let Some(ranges) = ranges {
        pages.select(&page_numbers(ranges, pages.page_count())?)?;
    }
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    let (mut count, mut runs, mut chars) = (0usize, 0usize, 0usize);
    for page in pages.by_ref() {
        let page = page?;
        let page_runs = page
            .items
            .iter()
            .filter_map(|item| match item {
                PageItem::GlyphRun(run) => Some(run.text.len()),
                _ => None,
            })
            .collect::<Vec<_>>();
        count += 1;
        runs += page_runs.len();
        chars += page_runs.iter().sum::<usize>();
        writeln!(
            out,
            "page {} items {} runs {}",
            page.number.get(),
            page.items.len(),
            page_runs.len()
        )?;
    }
    let warnings = pages.diagnostics().len();
    writeln!(
        out,
        "pages {count} of {} runs {runs} text bytes {chars} warnings {warnings}",
        pages.page_count()
    )?;
    Ok(())
}

fn typeset(pages: &str, path: &str) -> Result<()> {
    use weavon_ast::{
        Attr, Block, Caption, Cell, ColSpec, Format, Inline, Pandoc, Row, Table, TableBody,
        TableFoot, TableHead,
    };
    let pages: usize = pages.parse()?;
    let words = |text: &str| {
        let mut inlines = Vec::new();
        for (index, word) in text.split(' ').enumerate() {
            if index > 0 {
                inlines.push(Inline::Space);
            }
            inlines.push(Inline::Str(word.into()));
        }
        inlines
    };
    let row = |cells: Vec<String>| Row {
        attr: Attr::default(),
        cells: cells
            .iter()
            .map(|text| Cell {
                content: vec![Block::Plain(words(text))],
                ..Cell::default()
            })
            .collect(),
    };
    let mut blocks = Vec::new();
    for number in 1..=pages {
        let mut state = number as u64 * 2_654_435_761 + 1;
        let mut word = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            WORDS[(state >> 33) as usize % WORDS.len()]
        };
        blocks.push(Block::header(
            1,
            Attr::default(),
            words(&format!("Section {number}")),
        ));
        for _ in 0..3 {
            let text: Vec<&str> = (0..60).map(|_| word()).collect();
            blocks.push(Block::Para(words(&text.join(" "))));
        }
        let head = row((1..=4).map(|column| format!("Column {column}")).collect());
        let body = (1..5)
            .map(|line| {
                row((0..4)
                    .map(|column| format!("{} {}", word(), number * 10 + line * 4 + column))
                    .collect())
            })
            .collect();
        blocks.push(Block::Table(Box::new(Table {
            attr: Attr::default(),
            caption: Caption::default(),
            col_specs: vec![ColSpec::default(); 4],
            head: TableHead {
                attr: Attr::default(),
                rows: vec![head],
            },
            bodies: vec![TableBody {
                body,
                ..TableBody::default()
            }],
            foot: TableFoot::default(),
        })));
        if number < pages {
            blocks.push(Block::raw_block(Format("latex".into()), "\\newpage".into()));
        }
    }
    let doc = Pandoc {
        blocks,
        ..Pandoc::default()
    };
    let options = weavon_pdf::EmbeddedPdfOptions {
        max_pages: weavon_pdf::MAX_EMBEDDED_MAX_PAGES,
        ..weavon_pdf::EmbeddedPdfOptions::default()
    };
    let mut context = weavon_core::Context::pure();
    let pdf = weavon_pdf::write_embedded_pdf(&doc, &options, &mut context)?;
    std::fs::write(path, pdf)?;
    Ok(())
}

fn page_numbers(ranges: &str, count: usize) -> Result<Vec<PageNumber>> {
    let mut numbers = Vec::new();
    for part in ranges.split(',') {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        let last = if last.is_empty() {
            count.to_string()
        } else {
            last.to_owned()
        };
        for number in first.trim().parse::<u32>()?..=last.trim().parse::<u32>()? {
            numbers.push(PageNumber::new(number).ok_or("page 0")?);
        }
    }
    Ok(numbers)
}

const CATALOG: usize = 1;
const ROOT: usize = 2;
const REGULAR: usize = 3;
const BOLD: usize = 4;
const FIRST_GROUP: usize = 5;
/// The space between two words of a `TJ` line, in thousandths of the font size.
const WORD_SPACE: &str = "-278";

fn write(pages: &str, path: &str) -> Result<()> {
    const GROUP: usize = 50;
    let pages: usize = pages.parse()?;
    let groups = pages.div_ceil(GROUP);
    let first_page = FIRST_GROUP + groups;
    let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
    out.write_all(b"%PDF-1.7\n")?;
    let mut offsets = Vec::new();
    let mut at = 9usize;
    let mut object = |out: &mut std::io::BufWriter<std::fs::File>, body: &[u8]| -> Result<()> {
        offsets.push(at);
        let head = format!("{} 0 obj\n", offsets.len());
        out.write_all(head.as_bytes())?;
        out.write_all(body)?;
        out.write_all(b"\nendobj\n")?;
        at += head.len() + body.len() + 8;
        Ok(())
    };
    let catalog = format!("<< /Type /Catalog /Pages {ROOT} 0 R >>");
    object(&mut out, catalog.as_bytes())?;
    let kids: Vec<String> = (0..groups)
        .map(|group| format!("{} 0 R", FIRST_GROUP + group))
        .collect();
    let root = format!(
        "<< /Type /Pages /Kids [{}] /Count {pages} /MediaBox [0 0 612 792] >>",
        kids.join(" ")
    );
    object(&mut out, root.as_bytes())?;
    object(
        &mut out,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    )?;
    object(
        &mut out,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>",
    )?;
    for group in 0..groups {
        let first = group * GROUP;
        let last = (first + GROUP).min(pages);
        let kids: Vec<String> = (first..last)
            .map(|page| format!("{} 0 R", first_page + 2 * page))
            .collect();
        let node = format!(
            "<< /Type /Pages /Parent {ROOT} 0 R /Kids [{}] /Count {} >>",
            kids.join(" "),
            last - first
        );
        object(&mut out, node.as_bytes())?;
    }
    for page in 0..pages {
        let content = page_content(page + 1);
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(content.as_bytes())?;
        let data = encoder.finish()?;
        let dict = format!(
            "<< /Type /Page /Parent {} 0 R /Resources << /Font << /F1 {REGULAR} 0 R \
             /F2 {BOLD} 0 R >> >> /Contents {} 0 R >>",
            FIRST_GROUP + page / GROUP,
            first_page + 2 * page + 1
        );
        object(&mut out, dict.as_bytes())?;
        let mut body = format!(
            "<< /Length {} /Filter /FlateDecode >>\nstream\n",
            data.len()
        )
        .into_bytes();
        body.extend_from_slice(&data);
        body.extend_from_slice(b"\nendstream");
        object(&mut out, &body)?;
    }
    let count = offsets.len() + 1;
    let mut tail = format!("xref\n0 {count}\n0000000000 65535 f \n");
    for offset in &offsets {
        tail.push_str(&format!("{offset:010} 00000 n \n"));
    }
    tail.push_str(&format!(
        "trailer\n<< /Size {count} /Root {CATALOG} 0 R >>\nstartxref\n{at}\n%%EOF\n"
    ));
    out.write_all(tail.as_bytes())?;
    out.flush()?;
    Ok(())
}

fn page_content(number: usize) -> String {
    let mut state = number as u64 * 2_654_435_761 + 1;
    let mut word = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        WORDS[(state >> 33) as usize % WORDS.len()]
    };
    let mut content = format!("BT /F2 16 Tf 72 740 Td (Section {number}) Tj ET\n");
    let mut y = 716;
    for _ in 0..4 {
        for _ in 0..10 {
            let line: Vec<String> = (0..14).map(|_| format!("({})", word())).collect();
            content.push_str(&format!(
                "BT /F1 10 Tf 72 {y} Td [{}] TJ ET\n",
                line.join(WORD_SPACE)
            ));
            y -= 12;
        }
        y -= 8;
    }
    let (left, top, width, height) = (72, y - 10, 117, 18);
    for row in 0..=5 {
        let rule = top - row * height;
        content.push_str(&format!(
            "0.5 w {left} {rule} m {} {rule} l S\n",
            left + 4 * width
        ));
    }
    for column in 0..=4 {
        let x = left + column * width;
        content.push_str(&format!("0.5 w {x} {top} m {x} {} l S\n", top - 5 * height));
    }
    for row in 0..5 {
        for column in 0..4 {
            let cell = if row == 0 {
                format!("Column {}", column + 1)
            } else {
                format!("{} {}", word(), number * 10 + row * 4 + column)
            };
            content.push_str(&format!(
                "BT /F1 9 Tf {} {} Td ({cell}) Tj ET\n",
                left + column * width + 4,
                top - row * height - 13
            ));
        }
    }
    content.push_str(&format!("BT /F1 9 Tf 300 40 Td ({number}) Tj ET\n"));
    content
}
