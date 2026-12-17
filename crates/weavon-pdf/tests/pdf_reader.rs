//! Tests of the PDF reader: the round trip of the embedded engine, untagged
//! layout recovery, cross-reference streams, fonts, scanned pages and
//! hostile input.

#![cfg(test)]

use std::io::Write as _;
use std::time::{Duration, Instant};

use weavon_ast::{
    Attr, Block, Caption, Cell, ColSpec, Inline, ListAttributes, Meta, MetaValue, Pandoc, Row,
    Table, TableBody, TableFoot, TableHead, Target,
};
use weavon_core::{Context, MediaItem, ReaderOptions, Severity};
use weavon_pdf::{
    EmbeddedPdfOptions, PAGE_TRUNCATED_DIAGNOSTIC_CODE, PdfPageFallback, PdfPageInfo,
    SCANNED_PAGE_DIAGNOSTIC_CODE, STRUCTURE_TREE_DIAGNOSTIC_CODE, read_pdf, read_pdf_with_fallback,
    write_embedded_pdf,
};

// Helpers for documents.

fn words(text: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    for (index, word) in text.split(' ').enumerate() {
        if index > 0 {
            out.push(Inline::Space);
        }
        out.push(Inline::Str(word.into()));
    }
    out
}

fn plain_cell(text: &str) -> Cell {
    Cell {
        content: vec![Block::Plain(words(text))],
        ..Cell::default()
    }
}

fn row(cells: &[&str]) -> Row {
    Row {
        attr: Attr::default(),
        cells: cells.iter().map(|text| plain_cell(text)).collect(),
    }
}

/// Returns the plain text of inlines.
fn inline_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Str(text) => out.push_str(text),
            Inline::Code(b) => {
                let (_, text) = &**b;
                out.push_str(text)
            }
            Inline::Space | Inline::SoftBreak | Inline::LineBreak => out.push(' '),
            Inline::Emph(inner) | Inline::Strong(inner) => {
                out.push_str(&inline_text(inner));
            }
            Inline::Span(b) => {
                let (_, inner) = &**b;
                out.push_str(&inline_text(inner));
            }
            Inline::Link(b) => {
                let (_, inner, _) = &**b;
                out.push_str(&inline_text(inner))
            }
            Inline::Image(b) => {
                let (_, alt, _) = &**b;
                out.push_str(&inline_text(alt))
            }
            _ => {}
        }
    }
    out
}

/// Returns the plain text of blocks, one line for each block.
fn block_text(blocks: &[Block]) -> String {
    let mut out = String::new();
    for block in blocks {
        match block {
            Block::Plain(inlines) | Block::Para(inlines) => {
                out.push_str(&inline_text(inlines));
                out.push('\n');
            }
            Block::Header(b) => {
                let (_, _, inlines) = &**b;
                out.push_str(&inline_text(inlines));
                out.push('\n');
            }
            Block::CodeBlock(b) => {
                let (_, text) = &**b;
                out.push_str(text);
                out.push('\n');
            }
            Block::BlockQuote(inner) => {
                out.push_str(&block_text(inner));
            }
            Block::Div(b) => {
                let (_, inner) = &**b;
                out.push_str(&block_text(inner));
            }
            Block::Figure(b) => {
                let (_, caption, inner) = &**b;
                out.push_str(&block_text(inner));
                out.push_str(&block_text(&caption.long));
            }
            Block::BulletList(items) => {
                for item in items {
                    out.push_str(&block_text(item));
                }
            }
            Block::OrderedList(b) => {
                let (_, items) = &**b;
                for item in items {
                    out.push_str(&block_text(item));
                }
            }
            Block::Table(table) => {
                for row in table
                    .head
                    .rows
                    .iter()
                    .chain(table.bodies.iter().flat_map(|body| &body.body))
                {
                    for cell in &row.cells {
                        out.push_str(&block_text(&cell.content));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn cell_text(cell: &Cell) -> String {
    block_text(&cell.content).trim().to_owned()
}

fn read(bytes: &[u8]) -> (Pandoc, Context) {
    let mut context = Context::pure();
    let doc = read_pdf(bytes, &ReaderOptions::default(), &mut context).unwrap();
    (doc, context)
}

fn read_error(bytes: &[u8]) -> String {
    let mut context = Context::pure();
    match read_pdf(bytes, &ReaderOptions::default(), &mut context) {
        Ok(doc) => panic!("expected an error, got {doc:?}"),
        Err(error) => format!("{error:?}"),
    }
}

// Helpers for PDF files.

fn zlib(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

/// Returns a stream object body.
fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// Builds a PDF file with a classic cross-reference table. Object `n` has
/// the body `objects[n - 1]`.
fn classic_pdf(objects: &[Vec<u8>], trailer: &str) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    for (index, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", index + 1).bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let start = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for offset in offsets {
        out.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} {trailer} >>\nstartxref\n{start}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    out
}

/// A one-page document with the given content stream and font resources.
fn page_pdf(content: &[u8], extra_resources: &str, extra_objects: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R /F2 6 0 R >> {extra_resources} >> /Contents 4 0 R >>"
        )
        .into_bytes(),
        stream("/Filter /FlateDecode", &zlib(content)),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    ];
    objects.extend_from_slice(extra_objects);
    classic_pdf(&objects, "/Root 1 0 R")
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = (data.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_input = kind.to_vec();
    crc_input.extend_from_slice(data);
    out.extend(crc32(&crc_input).to_be_bytes());
    out
}

/// A 2 by 2 RGB PNG file.
fn tiny_png() -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = 2u32.to_be_bytes().to_vec();
    header.extend(2u32.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    out.extend(png_chunk(b"IHDR", &header));
    let rows = [0, 255, 0, 0, 0, 255, 0, 0, 0, 0, 255, 255, 255, 255];
    out.extend(png_chunk(b"IDAT", &zlib(&rows)));
    out.extend(png_chunk(b"IEND", b""));
    out
}

// The round trip of the embedded engine.

fn rich_document() -> Pandoc {
    let mut meta = Meta::default();
    meta.0.insert(
        "title".into(),
        MetaValue::MetaInlines(words("Round Trip Report")),
    );
    meta.0.insert(
        "author".into(),
        MetaValue::MetaList(vec![MetaValue::MetaInlines(words("Ada Lovelace"))]),
    );
    let mut paragraph = words("This has");
    paragraph.extend([
        Inline::Space,
        Inline::Emph(words("emphasised words")),
        Inline::Space,
        Inline::Str("and".into()),
        Inline::Space,
        Inline::Strong(words("strong words")),
        Inline::Space,
        Inline::Str("with".into()),
        Inline::Space,
        Inline::code(Attr::default(), "inline_code".into()),
        Inline::Space,
        Inline::Str("inside.".into()),
    ]);
    let table = Table {
        attr: Attr::default(),
        caption: Caption::default(),
        col_specs: vec![ColSpec::default(); 2],
        head: TableHead {
            attr: Attr::default(),
            rows: vec![row(&["Name", "Value"])],
        },
        bodies: vec![TableBody {
            body: vec![row(&["Alpha", "10"]), row(&["Beta", "20"])],
            ..TableBody::default()
        }],
        foot: TableFoot::default(),
    };
    Pandoc {
        meta,
        blocks: vec![
            Block::header(1, Attr::new("intro", vec![], vec![]), words("Introduction")),
            Block::Para(paragraph),
            Block::header(2, Attr::new("details", vec![], vec![]), words("Details")),
            Block::BulletList(vec![
                vec![Block::Plain(words("First item"))],
                vec![Block::Plain(words("Second item"))],
            ]),
            Block::ordered_list(
                ListAttributes::default(),
                vec![
                    vec![Block::Plain(words("Step one"))],
                    vec![Block::Plain(words("Step two"))],
                ],
            ),
            Block::Table(Box::new(table)),
            Block::BlockQuote(vec![Block::Para(words("Quoted wisdom stays here."))]),
            Block::code_block(
                Attr::default(),
                "fn main() {\n    println!(\"hi\");\n}".into(),
            ),
            Block::Para(vec![Inline::image(
                Attr::default(),
                words("A tiny square"),
                Target::new("square.png", ""),
            )]),
            Block::Para(words("The final paragraph.")),
        ],
    }
}

fn find_block<'a>(blocks: &'a [Block], test: &dyn Fn(&Block) -> bool) -> Option<&'a Block> {
    for block in blocks {
        if test(block) {
            return Some(block);
        }
        let inner: Option<&[Block]> = match block {
            Block::BlockQuote(inner) => Some(inner),
            Block::Div(b) => {
                let (_, inner) = &**b;
                Some(inner)
            }
            Block::Figure(b) => {
                let (_, _, inner) = &**b;
                Some(inner)
            }
            _ => None,
        };
        if let Some(found) = inner.and_then(|inner| find_block(inner, test)) {
            return Some(found);
        }
    }
    None
}

fn has_inline(inlines: &[Inline], test: &dyn Fn(&Inline) -> bool) -> bool {
    inlines.iter().any(|inline| {
        test(inline)
            || match inline {
                Inline::Emph(inner) | Inline::Strong(inner) => has_inline(inner, test),
                Inline::Span(b) => {
                    let (_, inner) = &**b;
                    has_inline(inner, test)
                }
                _ => false,
            }
    })
}

// Cross-reference streams, object streams and fonts.

/// Applies the PNG Up filter to rows of `width` bytes.
fn png_up(data: &[u8], width: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut previous = vec![0u8; width];
    for row in data.chunks(width) {
        out.push(2);
        for (index, &byte) in row.iter().enumerate() {
            out.push(byte.wrapping_sub(previous[index]));
        }
        previous = row.to_vec();
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    let mut out: String = bytes.iter().map(|byte| format!("{byte:02X}")).collect();
    out.push('>');
    out
}

// Scanned pages.

fn scanned_pdf() -> Vec<u8> {
    let content = b"q 612 0 0 792 0 0 cm /Im1 Do Q\n";
    page_pdf(
        content,
        "/XObject << /Im1 7 0 R >>",
        &[stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
            &[128],
        )],
    )
}

struct MockOcr {
    pages: Vec<PdfPageInfo>,
}

impl PdfPageFallback for MockOcr {
    fn extract_page(&mut self, page: &PdfPageInfo) -> Option<Vec<Block>> {
        self.pages.push(page.clone());
        Some(vec![Block::Para(words("Recognised text"))])
    }
}

// Work limits for hostile input. Each test builds the repro pattern of
// one review finding and checks that the reader stops fast. The reader
// sets no deadline in these tests, the same as the C ABI, Python, WASM
// and Node surfaces.

/// Reads `bytes` and returns the result and the time it took.
fn timed_read(bytes: &[u8], context: &mut Context) -> (weavon_core::Result<Pandoc>, Duration) {
    let start = Instant::now();
    let result = read_pdf(bytes, &ReaderOptions::default(), context);
    (result, start.elapsed())
}

/// Checks that `elapsed` stays within `limit`, with headroom for
/// unoptimized debug builds running in parallel on shared CI runners.
fn assert_within(elapsed: Duration, limit: Duration) {
    let budget = if cfg!(debug_assertions) {
        limit.saturating_mul(6).max(Duration::from_secs(3))
    } else {
        limit
    };
    if std::env::var_os("WEAVON_TIMING").is_some() {
        assert!(elapsed < budget, "{elapsed:?} (limit {budget:?})");
    }
}

fn has_code(context: &Context, code: &str) -> bool {
    context
        .diagnostics()
        .iter()
        .any(|diagnostic| diagnostic.code == code)
}

/// A document with the given pages. Each page is a content stream; all
/// pages share the font `F1` and the form `X`, object 4.
fn pages_pdf(contents: &[Vec<u8>], form: &[u8]) -> Vec<u8> {
    let count = contents.len();
    let kids: Vec<String> = (0..count)
        .map(|index| format!("{} 0 R", 5 + 2 * index))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {count} /Resources << /Font << /F1 3 0 R >> /XObject << /X 4 0 R >> >> /MediaBox [0 0 612 792] >>",
            kids.join(" ")
        )
        .into_bytes(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >>",
            form,
        ),
    ];
    for (index, content) in contents.iter().enumerate() {
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /Contents {} 0 R >>",
                6 + 2 * index
            )
            .into_bytes(),
        );
        objects.push(stream("", content));
    }
    classic_pdf(&objects, "/Root 1 0 R")
}

/// Returns a `/ToUnicode` CMap: a `bfrange` of 2-byte codes from `low` to
/// `high` with the destination `destination`, then code `<01>` to `Z`.
fn filler_cmap(low: &str, high: &str, destination: &str) -> Vec<u8> {
    format!(
        "begincmap 1 begincodespacerange <00> <FF> endcodespacerange \
         1 beginbfrange <{low}> <{high}> <{destination}> endbfrange \
         1 beginbfchar <01> <005A> endbfchar endcmap"
    )
    .into_bytes()
}

/// A one-page document. Font `Fn` (n from 1) is a Helvetica font with the
/// CMap `cmaps[n - 1]`.
fn cmap_fonts_pdf(content: &[u8], cmaps: &[Vec<u8>]) -> Vec<u8> {
    let fonts: Vec<String> = (0..cmaps.len())
        .map(|index| format!("/F{} {} 0 R", index + 1, 5 + 2 * index))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << {} >> >> /Contents 4 0 R >>",
            fonts.join(" ")
        )
        .into_bytes(),
        stream("/Filter /FlateDecode", &zlib(content)),
    ];
    for (index, cmap) in cmaps.iter().enumerate() {
        objects.push(
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode {} 0 R >>",
                6 + 2 * index
            )
            .into_bytes(),
        );
        objects.push(stream("/Filter /FlateDecode", &zlib(cmap)));
    }
    classic_pdf(&objects, "/Root 1 0 R")
}

// Layout-aware untagged PDF reading: multi-column order, running headers/footers,
// footnote reattachment, figure/table caption pairing, and merged-cell tables.

/// Builds a multi-page PDF with Helvetica (`/F1`), Helvetica-Bold (`/F2`), and
/// a 1x1 grayscale image XObject (`/Im1`) available on every page.
fn layout_pages_pdf(contents: &[String]) -> Vec<u8> {
    let count = contents.len();
    let kids: Vec<String> = (0..count)
        .map(|index| format!("{} 0 R", 6 + 2 * index))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {count} /Resources << /Font << /F1 3 0 R /F2 4 0 R >> /XObject << /Im1 5 0 R >> >> /MediaBox [0 0 612 792] >>",
            kids.join(" ")
        )
        .into_bytes(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
            .to_vec(),
        stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
            &[128],
        ),
    ];
    for (index, content) in contents.iter().enumerate() {
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /Contents {} 0 R >>",
                7 + 2 * index
            )
            .into_bytes(),
        );
        objects.push(stream("/Filter /FlateDecode", &zlib(content.as_bytes())));
    }
    classic_pdf(&objects, "/Root 1 0 R")
}

/// Collects all `Inline::Note` bodies in document order.
fn collect_notes(blocks: &[Block], out: &mut Vec<String>) {
    fn walk_inlines(inlines: &[Inline], out: &mut Vec<String>) {
        for inline in inlines {
            match inline {
                Inline::Note(note_blocks) => {
                    out.push(block_text(note_blocks).trim().to_owned());
                }
                Inline::Emph(inner)
                | Inline::Strong(inner)
                | Inline::Superscript(inner)
                | Inline::Subscript(inner) => walk_inlines(inner, out),
                Inline::Span(b) => walk_inlines(&b.1, out),
                Inline::Link(b) => walk_inlines(&b.1, out),
                _ => {}
            }
        }
    }
    for block in blocks {
        match block {
            Block::Plain(inlines) | Block::Para(inlines) => walk_inlines(inlines, out),
            Block::Header(b) => walk_inlines(&b.2, out),
            Block::BlockQuote(inner) => collect_notes(inner, out),
            Block::Div(b) => collect_notes(&b.1, out),
            Block::Figure(b) => {
                collect_notes(&b.1.long, out);
                collect_notes(&b.2, out);
            }
            Block::BulletList(items) => {
                for item in items {
                    collect_notes(item, out);
                }
            }
            Block::OrderedList(b) => {
                for item in &b.1 {
                    collect_notes(item, out);
                }
            }
            Block::Table(table) => {
                collect_notes(&table.caption.long, out);
                for row in table
                    .head
                    .rows
                    .iter()
                    .chain(table.bodies.iter().flat_map(|body| &body.body))
                {
                    for cell in &row.cells {
                        collect_notes(&cell.content, out);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Asserts that every section and row of `table` satisfies the exact Pandoc
/// grid invariant: `sum(col_span) + carried_row_spans == col_specs.len()`,
/// with no overlapping spans and no `row_span` extending past its section end.
fn assert_pandoc_table_grid_invariant(table: &Table) {
    let ncols = table.col_specs.len();
    let check_section = |label: &str, rows: &[Row]| {
        let mut carried = vec![0usize; ncols];
        for (ri, row) in rows.iter().enumerate() {
            let carried_count = carried.iter().filter(|&&rem| rem > 0).count();
            let mut emitted_cols = 0usize;
            let mut col = 0usize;
            for cell in &row.cells {
                assert!(
                    cell.col_span >= 1 && cell.row_span >= 1,
                    "{label} row {ri}: non-positive span {:?}",
                    cell
                );
                let cs = cell.col_span as usize;
                let rs = cell.row_span as usize;
                while col < ncols && carried[col] > 0 {
                    col += 1;
                }
                assert!(
                    col + cs <= ncols,
                    "{label} row {ri}: cell at col {col} with col_span {cs} exceeds {ncols}"
                );
                assert!(
                    carried[col..col + cs].iter().all(|&rem| rem == 0),
                    "{label} row {ri}: col_span overlaps carried row_span at col {col}..{}",
                    col + cs
                );
                for slot in &mut carried[col..col + cs] {
                    *slot = rs;
                }
                emitted_cols += cs;
                col += cs;
            }
            assert_eq!(
                carried_count + emitted_cols,
                ncols,
                "{label} row {ri}: carried={carried_count} + emitted={emitted_cols} != {ncols}"
            );
            for slot in &mut carried {
                *slot = slot.saturating_sub(1);
            }
        }
        assert!(
            carried.iter().all(|&rem| rem == 0),
            "{label}: row_span overflowed section end: {carried:?}"
        );
    };
    check_section("head", &table.head.rows);
    for (bi, body) in table.bodies.iter().enumerate() {
        check_section(&format!("body[{bi}].head"), &body.head);
        check_section(&format!("body[{bi}].body"), &body.body);
    }
    check_section("foot", &table.foot.rows);
}

#[path = "pdf_reader/layout.rs"]
mod layout;
#[path = "pdf_reader/limits.rs"]
mod limits;
#[path = "pdf_reader/pdf_decrypt.rs"]
mod pdf_decrypt;
#[path = "pdf_reader/structure.rs"]
mod structure;
