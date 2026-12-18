//! Block locators follow ADR 0002 rules 9 and 10.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use weavon::ast::{Block, Caption, Inline, Pandoc, Row, Table};
use weavon::locator::{BlockNo, PageNo, Part};
use weavon::shared::{stringify, stringify_meta};
use weavon::{FormatId, Result, formats};
use weavon_index::{
    BlockKind, BlockLocator, Corpus, CorpusEntry, CorpusIndex, DocPath, DocumentText, FileStamp,
    IndexBuilder, IndexConfig, IndexError, IndexStore, Interrupt, TextBlock,
};

use super::super::document::{LoadOptions, load_bytes, native_context};

const STORE: &str = ".weavon/index";
const DOCUMENT_TIME: Duration = Duration::from_secs(30);
const TITLE_CHARS: usize = 160;

pub(super) fn store(root: &Path) -> IndexStore {
    IndexStore::new(root.join(STORE))
}

pub(super) fn index_error(error: IndexError) -> weavon::Error {
    crate::app_err_fmt(format_args!("{error}"))
}

pub(super) struct Folder {
    root: PathBuf,
    pub(super) failed: Vec<(String, String)>,
}

impl Folder {
    pub(super) fn new(root: &Path) -> Self {
        Folder {
            root: root.to_path_buf(),
            failed: Vec::new(),
        }
    }

    fn fail(&mut self, path: &str, cause: impl std::fmt::Display) {
        self.failed.push((path.to_owned(), cause.to_string()));
    }
}

impl Corpus for Folder {
    fn list(&mut self) -> std::result::Result<Vec<CorpusEntry>, IndexError> {
        let mut entries = Vec::new();
        let mut folders = vec![(self.root.clone(), String::new())];
        while let Some((dir, prefix)) = folders.pop() {
            let listing = match std::fs::read_dir(&dir) {
                Ok(listing) => listing,
                Err(error) if prefix.is_empty() => return Err(IndexError::Io(error)),
                Err(error) => {
                    self.fail(&prefix, error);
                    continue;
                }
            };
            for entry in listing {
                let entry = entry.map_err(IndexError::Io)?;
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                let path = if prefix.is_empty() {
                    name.clone()
                } else {
                    weavon_data::concat3(&prefix, "/", &name)
                };
                let kind = entry.file_type().map_err(IndexError::Io)?;
                if kind.is_dir() {
                    folders.push((entry.path(), path));
                } else if kind.is_file()
                    && indexed(&name)
                    && let Ok(path) = DocPath::new(path)
                {
                    let meta = entry.metadata().map_err(IndexError::Io)?;
                    entries.push(CorpusEntry {
                        path,
                        stamp: stamp(&meta),
                    });
                }
            }
        }
        Ok(entries)
    }

    fn read(&mut self, path: &DocPath, max_bytes: u64) -> std::result::Result<Vec<u8>, IndexError> {
        let limit = usize::try_from(max_bytes).unwrap_or(usize::MAX);
        match weavon::read_regular_nofollow_file(&self.root.join(path.as_str()), Some(limit)) {
            Ok(bytes) => Ok(bytes),
            Err(error) => {
                self.fail(path.as_str(), error);
                Ok(Vec::new())
            }
        }
    }

    fn extract(
        &mut self,
        path: &DocPath,
        bytes: &[u8],
    ) -> std::result::Result<DocumentText, IndexError> {
        if bytes.is_empty() {
            return Ok(DocumentText::default());
        }
        let name = self.root.join(path.as_str());
        match document_text(&name.to_string_lossy(), bytes) {
            Ok(text) => Ok(text),
            Err(error) => {
                self.fail(path.as_str(), error);
                Ok(DocumentText::default())
            }
        }
    }
}

fn indexed(name: &str) -> bool {
    formats::native_extension_format(name).is_some()
        || Path::new(name)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("txt"))
}

fn stamp(meta: &std::fs::Metadata) -> FileStamp {
    let since_epoch = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
        .unwrap_or_default();
    FileStamp {
        mtime_secs: i64::try_from(since_epoch.as_secs()).unwrap_or(i64::MAX),
        mtime_nanos: since_epoch.subsec_nanos(),
        size: meta.len(),
    }
}

pub(super) fn current_index(root: &Path, config: &IndexConfig) -> Result<(CorpusIndex, Folder)> {
    let none = Interrupt::none();
    let mut folder = Folder::new(root);
    let stored = store(root).load(config, &none).ok().flatten();
    let index = match stored {
        Some(stored) => stored.update(&mut folder, &none).map_err(index_error)?.0,
        None => {
            let mut builder = IndexBuilder::new(config.clone());
            builder.sync(&mut folder, &none).map_err(index_error)?;
            builder.build(&none).map_err(index_error)?
        }
    };
    Ok((index, folder))
}

pub(super) fn document_text(name: &str, bytes: &[u8]) -> Result<DocumentText> {
    let mut context = native_context();
    context.set_deadline(Instant::now().checked_add(DOCUMENT_TIME));
    let format = formats::native_input_format(name, bytes)?;
    if FormatId::from_name(format) == Some(FormatId::Pdf) {
        return pdf_text(bytes, &context);
    }
    let loaded = load_bytes(bytes, name, &LoadOptions::default(), &mut context)?;
    Ok(with_fallback_title(DocumentText {
        format: loaded.format,
        title: title(&loaded.doc),
        blocks: located(&loaded.doc.blocks, |block| Part::DocBlock { block }),
    }))
}

fn pdf_text(bytes: &[u8], context: &weavon::Context) -> Result<DocumentText> {
    let mut text = DocumentText {
        format: FormatId::Pdf.as_str().to_owned(),
        ..DocumentText::default()
    };
    for result in weavon_pdf::extract_pdf_pages(bytes, context)?.into_page_blocks() {
        let (number, blocks) = result?;
        let Some(page) = PageNo::new(number.get()) else {
            break;
        };
        text.blocks
            .extend(located(&blocks, |block| Part::Block { page, block }));
    }
    Ok(with_fallback_title(text))
}

fn title(doc: &Pandoc) -> String {
    doc.meta
        .get("title")
        .map(|title| stringify_meta(title).trim().to_owned())
        .unwrap_or_default()
}

fn with_fallback_title(mut text: DocumentText) -> DocumentText {
    if let Some(first) = text.blocks.first().filter(|_| text.title.is_empty()) {
        let line = !first.text.contains('\n') && first.text.chars().count() <= TITLE_CHARS;
        let sentence = first.text.ends_with(['.', '!', '?', ':', ';', ',']);
        if line && (first.kind == BlockKind::Heading || !sentence) {
            text.title = first.text.clone();
        }
    }
    text
}

fn located(blocks: &[Block], part: impl Fn(BlockNo) -> Part) -> Vec<TextBlock> {
    blocks
        .iter()
        .zip(1u32..)
        .filter_map(|(block, number)| {
            let mut text = String::new();
            push_block(block, &mut text);
            let text = text.trim_end_matches('\n');
            if text.trim().is_empty() {
                return None;
            }
            Some(TextBlock {
                kind: if matches!(block, Block::Header(..)) {
                    BlockKind::Heading
                } else {
                    BlockKind::Body
                },
                locator: BlockLocator::from_part(&part(BlockNo::new(number)?)),
                text: text.to_owned(),
                source_span: None,
            })
        })
        .collect()
}

fn push_block(block: &Block, out: &mut String) {
    match block {
        Block::Plain(inlines) | Block::Para(inlines) => push_lines_at_breaks(out, inlines),
        Block::Header(header) => push_line(out, &stringify(&header.2)),
        Block::LineBlock(lines) => lines
            .iter()
            .for_each(|line| push_line(out, &stringify(line))),
        Block::CodeBlock(code) => push_line(out, &code.1),
        Block::RawBlock(_) | Block::HorizontalRule => {}
        Block::BlockQuote(blocks) => push_blocks(blocks, out),
        Block::Div(div) => push_blocks(&div.1, out),
        Block::Figure(figure) => {
            push_blocks(&figure.2, out);
            push_caption(&figure.1, out);
        }
        Block::BulletList(items) => items.iter().for_each(|item| push_blocks(item, out)),
        Block::OrderedList(list) => list.1.iter().for_each(|item| push_blocks(item, out)),
        Block::DefinitionList(items) => {
            for (term, definitions) in items {
                push_line(out, &stringify(term));
                definitions
                    .iter()
                    .for_each(|definition| push_blocks(definition, out));
            }
        }
        Block::Table(table) => push_table(table, out),
    }
}

fn push_blocks(blocks: &[Block], out: &mut String) {
    blocks.iter().for_each(|block| push_block(block, out));
}

fn push_lines_at_breaks(out: &mut String, inlines: &[Inline]) {
    inlines
        .split(|inline| matches!(inline, Inline::SoftBreak | Inline::LineBreak))
        .for_each(|line| push_line(out, &stringify(line)));
}

fn push_line(out: &mut String, line: &str) {
    let line = line.trim();
    if !line.is_empty() {
        out.push_str(line);
        out.push('\n');
    }
}

fn push_caption(caption: &Caption, out: &mut String) {
    push_blocks(&caption.long, out);
}

fn push_table(table: &Table, out: &mut String) {
    let rows = table
        .head
        .rows
        .iter()
        .chain(
            table
                .bodies
                .iter()
                .flat_map(|body| body.head.iter().chain(&body.body)),
        )
        .chain(&table.foot.rows);
    let mut width = 0;
    for row in rows {
        width = width.max(row.cells.len());
        push_row(row, out);
    }
    let mut caption = String::new();
    push_caption(&table.caption, &mut caption);
    let caption = one_line(&caption);
    if !caption.is_empty() {
        out.push_str(&caption);
        (1..width).for_each(|_| out.push('\t'));
        out.push('\n');
    }
}

fn push_row(row: &Row, out: &mut String) {
    for (at, cell) in row.cells.iter().enumerate() {
        if at > 0 {
            out.push('\t');
        }
        let mut text = String::new();
        push_blocks(&cell.content, &mut text);
        out.push_str(&one_line(&text));
    }
    out.push('\n');
}

fn one_line(text: &str) -> String {
    text.split(['\n', '\t'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(markdown: &str) -> Vec<(BlockKind, String, String)> {
        document_text("a.md", markdown.as_bytes())
            .unwrap()
            .blocks
            .into_iter()
            .map(|block| (block.kind, block.locator.as_str().to_owned(), block.text))
            .collect()
    }

    #[test]
    fn a_block_keeps_the_number_of_its_top_level_block() {
        let found = blocks("# Terms\n\nPay in *30* days.\n\n---\n\n- one\n- two\n");
        let want = [
            (BlockKind::Heading, "b1", "Terms"),
            (BlockKind::Body, "b2", "Pay in 30 days."),
            (BlockKind::Body, "b4", "one\ntwo"),
        ];
        assert_eq!(found.len(), want.len());
        for ((kind, locator, text), (want_kind, want_locator, want_text)) in found.iter().zip(want)
        {
            assert_eq!(
                (kind, locator.as_str(), text.as_str()),
                (&want_kind, want_locator, want_text)
            );
        }
    }

    #[test]
    fn a_document_with_no_title_takes_its_first_short_line() {
        let title = |text: &str| document_text("a.txt", text.as_bytes()).unwrap().title;
        assert_eq!(title("---\ntitle: Set\n---\n\nFirst Line\n"), "Set");
        assert_eq!(
            title("# Payment terms\n\nPay in 30 days.\n"),
            "Payment terms"
        );
        assert_eq!(
            title("Master Services Agreement\n\nText.\n"),
            "Master Services Agreement"
        );
        assert_eq!(title("Pay in 30 days.\n\nText\n"), "");
        assert_eq!(title(&"Long words ".repeat(20)), "");
        assert_eq!(title("One line\nand two\n"), "");
    }

    #[test]
    fn each_line_of_a_paragraph_stays_a_line() {
        let found = blocks("# R\n\n[1] A. One. *Title* One.\n[2] B. Two.  \nThree\n");
        assert_eq!(found[1].2, "[1] A. One. Title One.\n[2] B. Two.\nThree");
    }

    #[test]
    fn a_table_gives_one_line_for_each_row_and_the_caption_last() {
        let found = blocks("| Item | Price |\n|---|---|\n| Tea | 4 |\n| Cake | 6 |\n\n: Prices\n");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].2, "Item\tPrice\nTea\t4\nCake\t6\nPrices\t");
    }

    #[test]
    fn pdf_blocks_match_individual_pages_including_blank_pages_and_shared_fonts() {
        let mut pdf = String::from("%PDF-1.7\n1 0 obj <</Type/Catalog/Pages 2 0 R>> endobj\n");
        let kids = (4..=11).map(|id| format!("{id} 0 R ")).collect::<String>();
        pdf.push_str(&format!(
            "2 0 obj <</Type/Pages/Count 8/Kids[{kids}]/MediaBox[0 0 612 792]/Resources<</Font<</F1 3 0 R>>>>>> endobj\n"
        ));
        pdf.push_str("3 0 obj <</Type/Font/Subtype/Type1/BaseFont/Helvetica>> endobj\n");
        for id in 4..=11 {
            let stream = id + 8;
            let body = if id == 5 {
                String::new()
            } else {
                format!("BT /F1 12 Tf 72 760 Td (Header) Tj 0 -80 Td (Text {id}) Tj ET")
            };
            pdf.push_str(&format!(
                "{id} 0 obj <</Type/Page/Parent 2 0 R/Contents {stream} 0 R>> endobj\n\
                 {stream} 0 obj <</Length {}>>\nstream\n{body}\nendstream\nendobj\n",
                body.len()
            ));
        }
        pdf.push_str("trailer <</Root 1 0 R/Info <</Title (File title)>>>>\n%%EOF\n");
        let mut expected = DocumentText {
            format: "pdf".into(),
            ..Default::default()
        };
        for number in 1..=8 {
            let mut context = native_context();
            let copy = weavon::copy_pdf_page(pdf.as_bytes(), number, &context).unwrap();
            let loaded =
                load_bytes(&copy, "one.pdf", &LoadOptions::default(), &mut context).unwrap();
            let page = PageNo::new(number as u32).unwrap();
            expected
                .blocks
                .extend(located(&loaded.doc.blocks, |block| Part::Block {
                    page,
                    block,
                }));
        }
        let actual = document_text("book.pdf", pdf.as_bytes()).unwrap();
        assert_eq!(actual, with_fallback_title(expected));
        assert_eq!(actual.title, "Header");
        assert_eq!(actual.blocks.last().unwrap().locator.as_str(), "p8/b2");
    }
}
