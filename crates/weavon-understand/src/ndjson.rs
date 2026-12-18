use std::io::Write;

use weavon_ast::json::{JsonWriter, value_to_json};
use weavon_core::locator::{BlockNo, Locator, PageNo, Part};
use weavon_core::{Error, Result};
use weavon_pages::{PageNumber, Rect};

use crate::{AnalysisMode, BlockKind, PageUnderstanding, PositionedBlock, SumAxis, TableReport};

const SCHEMA_VERSION: u64 = 1;

/// Writes analysed pages as provenance records in NDJSON, one JSON object
/// on each line.
///
/// Each call of [`Self::write_page`] writes one `page` record, then one
/// `block` record for each block of the page in reading order. The writer
/// builds one record at a time and gives it to `out` in one `write_all`
/// call, so its memory does not grow with the number of pages. It keeps
/// only the column boxes of the last table of the page before. Wrap a file
/// in a [`std::io::BufWriter`].
///
/// Each record has these fields:
///
/// - `schema_version`: 1.
/// - `record`: `page` or `block`.
/// - `coord_origin`: `top-left`. Coordinates are in points of the shown
///   page, with y going down.
/// - `page`: the position of the page in the stream, from 1.
/// - `original_page`: the number of the page in the source, so pages 10 to
///   12 of a document keep the numbers 10 to 12.
/// - `page_label`: the label that the caller gave, or `null`.
/// - `bbox`: only in a block record, the box `{"l", "t", "r", "b"}` of the
///   block.
/// - `page_w`, `page_h`: the size of the shown page.
/// - `locator`: `SOURCE#pN` for a page and `SOURCE#pN/bM` for block `M` of
///   the page, by ADR 0002, with `N` the original page.
/// - `segmentation_version` and `analysis_id`: the analysis that numbered
///   the blocks, by ADR 0003 and ADR 0012.
/// - `analysis_mode`: `document_wide`, `prior_pages` or `page_local`, from
///   [`AnalysisMode`].
///
/// A page record ends with `blocks`, the number of block records that
/// follow it. A block record ends with these fields:
///
/// - `element_type`: `heading`, `paragraph`, `bullet_list`,
///   `ordered_list`, `table`, `code_block`, `figure`, `running_header` or
///   `running_footer`. A heading also has `level`.
/// - `confidence`: the score of a recognition model. It is `null`, because
///   the blocks come from the text and the geometry of the page alone.
/// - `furniture`: `true` for a running header or a running footer. A page
///   number in a margin band is one of them.
/// - `block`: the block in Pandoc JSON.
/// - `table`: only for a table, its [`TableReport`] as `columns` (boxes),
///   `rows`, `header_rows`, `columns_in_order`, `sums` and `continues`.
///   `continues` is the locator of the table that the table continues, or
///   `null`. A table continues a table when it is the first block of its
///   page that is not furniture, the other table is the last such block of
///   the page before in the source, both tables have their columns in
///   order, and each column overlaps the column of the same place in the
///   other table more than any other column. The rows of each part keep
///   the `original_page` of their own record.
///
/// ```
/// use weavon_core::{Context, PureHost};
/// use weavon_pages::{GlyphRun, Page, PageBoxes, PageItem, PageNumber, Rect};
/// use weavon_understand::{NdjsonWriter, UnderstandOptions, understand_page};
///
/// let media = Rect::new(0.0, 0.0, 612.0, 792.0).ok_or("bad media box")?;
/// let number = PageNumber::new(12).ok_or("page 0")?;
/// let mut page = Page::new(number, PageBoxes::new(media));
/// let body = Rect::new(72.0, 160.0, 300.0, 170.0).ok_or("bad box")?;
/// page.items.push(PageItem::GlyphRun(GlyphRun::new("Body", 10.0, "Total revenue rose.", body)));
///
/// let context = Context::new(Box::new(PureHost::default()));
/// let understood = understand_page(&page, None, &UnderstandOptions::default(), &context)?;
/// let mut writer = NdjsonWriter::new(Vec::new(), "report.pdf")?;
/// writer.write_page(&understood, Some("xii"))?;
///
/// let text = String::from_utf8(writer.into_inner())?;
/// let lines: Vec<&str> = text.lines().collect();
/// assert_eq!(lines.len(), 2);
/// assert!(lines[1].contains(r#""page":1,"original_page":12,"page_label":"xii""#));
/// assert!(lines[1].contains(r#""locator":"report.pdf#p12/b1""#));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct NdjsonWriter<W: Write> {
    out: W,
    source: String,
    pages: u32,
    open_table: Option<OpenTable>,
}

struct OpenTable {
    original_page: u32,
    locator: String,
    columns: Vec<Rect>,
}

struct Place<'a> {
    position: u32,
    page: &'a PageUnderstanding,
    label: Option<&'a str>,
}

impl<W: Write> NdjsonWriter<W> {
    /// A writer of the records of the source `source`, the path that each
    /// locator starts with.
    ///
    /// # Errors
    ///
    /// [`Error::Option`] when `source` is empty or holds a control
    /// character, because no locator can start with it.
    pub fn new(out: W, source: impl Into<String>) -> Result<Self> {
        let source = source.into();
        locator(&source, PageNumber::FIRST, None)?;
        Ok(Self {
            out,
            source,
            pages: 0,
            open_table: None,
        })
    }

    /// Writes the page record and the block records of one page. `label` is
    /// the page label of the source, for example `xii`.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when `out` refuses a write, and [`Error::Option`] when
    /// the stream already has [`u32::MAX`] pages or the page has more than
    /// [`u32::MAX`] blocks.
    pub fn write_page(&mut self, page: &PageUnderstanding, label: Option<&str>) -> Result<()> {
        let position = self
            .pages
            .checked_add(1)
            .ok_or_else(|| Error::Option("a stream has at most u32::MAX pages".into()))?;
        let place = Place {
            position,
            page,
            label,
        };
        let page_locator = locator(&self.source, page.page, None)?;
        let mut json = JsonWriter::new();
        json.object(|w| {
            place.fields(w, "page", None, &page_locator);
            w.field_usize("blocks", page.blocks.len());
        });
        self.emit(json)?;
        let mut body =
            (0..page.blocks.len()).filter(|&index| !is_furniture(page.blocks[index].source.kind));
        let first = body.next();
        let last = body.next_back().or(first);
        let continues = self.continued(page, first.map(|index| &page.blocks[index]));
        let mut open_table = None;
        for (index, block) in page.blocks.iter().enumerate() {
            let block_locator = locator(&self.source, page.page, Some(index))?;
            let link = (first == Some(index))
                .then_some(continues.as_deref())
                .flatten();
            let mut json = JsonWriter::new();
            json.object(|w| {
                place.fields(w, "block", Some(block.source.bbox), &block_locator);
                block_fields(w, block, link);
            });
            self.emit(json)?;
            if last == Some(index) {
                open_table = block
                    .table
                    .as_ref()
                    .filter(|table| table.columns_in_order)
                    .map(|table| OpenTable {
                        original_page: page.page.get(),
                        locator: block_locator,
                        columns: table.columns.clone(),
                    });
            }
        }
        self.open_table = open_table;
        self.pages = position;
        Ok(())
    }

    /// The number of pages written.
    pub fn pages(&self) -> u32 {
        self.pages
    }

    /// The output.
    pub fn into_inner(self) -> W {
        self.out
    }

    fn continued(
        &self,
        page: &PageUnderstanding,
        first: Option<&PositionedBlock>,
    ) -> Option<String> {
        let open = self.open_table.as_ref()?;
        let table = first?.table.as_ref()?;
        let next_page = open.original_page.checked_add(1) == Some(page.page.get());
        (next_page && table.columns_in_order && same_columns(&open.columns, &table.columns))
            .then(|| open.locator.clone())
    }

    fn emit(&mut self, mut json: JsonWriter) -> Result<()> {
        json.raw("\n");
        self.out
            .write_all(json.as_str().as_bytes())
            .map_err(|error| {
                Error::Io(
                    weavon_ast::join_text!("cannot write a provenance record: ", error).into(),
                )
            })
    }
}

impl Place<'_> {
    fn fields(&self, w: &mut JsonWriter, record: &str, bbox: Option<Rect>, locator: &str) {
        let (width, height) = self.page.display_size;
        let analysis = &self.page.analysis;
        let analysis_id = match &analysis.fingerprint {
            Some(fingerprint) => format!("{}:{fingerprint}", analysis.segmentation_version),
            None => analysis.segmentation_version.clone(),
        };
        w.field_u64("schema_version", SCHEMA_VERSION)
            .field_str("record", record)
            .field_str("coord_origin", "top-left")
            .field_u64("page", self.position.into())
            .field_u64("original_page", self.page.page.get().into())
            .field_opt_str("page_label", self.label);
        if let Some(bbox) = bbox {
            w.field("bbox", |w| write_box(w, bbox));
        }
        w.field_raw("page_w", &coordinate(width))
            .field_raw("page_h", &coordinate(height))
            .field_str("locator", locator)
            .field_str("segmentation_version", &analysis.segmentation_version)
            .field_str("analysis_id", &analysis_id)
            .field_str("analysis_mode", mode_name(self.page.mode));
    }
}

fn block_fields(w: &mut JsonWriter, block: &PositionedBlock, continues: Option<&str>) {
    let kind = block.source.kind;
    w.field_str("element_type", kind_name(kind));
    if let BlockKind::Heading { level } = kind {
        w.field_u64("level", level.into());
    }
    w.field_null("confidence")
        .field_bool("furniture", is_furniture(kind))
        .field_raw("block", &value_to_json(&block.block));
    if let Some(table) = &block.table {
        w.field("table", |w| {
            w.object(|w| table_fields(w, table, continues));
        });
    }
}

fn table_fields(w: &mut JsonWriter, table: &TableReport, continues: Option<&str>) {
    w.field("columns", |w| {
        w.array(|w| {
            for &column in &table.columns {
                w.item(|w| write_box(w, column));
            }
        });
    })
    .field_usize("rows", table.rows)
    .field_usize("header_rows", table.header_rows)
    .field_bool("columns_in_order", table.columns_in_order)
    .field_opt_str("continues", continues)
    .field("sums", |w| {
        w.array(|w| {
            for check in &table.sums {
                w.item(|w| {
                    w.object(|w| {
                        let axis = match check.axis {
                            SumAxis::Column => "column",
                            SumAxis::Row => "row",
                        };
                        w.field_str("axis", axis)
                            .field_usize("row", check.row)
                            .field_usize("column", check.column)
                            .field_str("stated", &check.stated.to_string())
                            .field_str("computed", &check.computed.to_string())
                            .field_bool("holds", check.holds());
                    });
                });
            }
        });
    });
}

fn write_box(w: &mut JsonWriter, bbox: Rect) {
    w.object(|w| {
        w.field_raw("l", &coordinate(bbox.x0()))
            .field_raw("t", &coordinate(bbox.y0()))
            .field_raw("r", &coordinate(bbox.x1()))
            .field_raw("b", &coordinate(bbox.y1()));
    });
}

fn coordinate(value: f32) -> String {
    ((f64::from(value) * 100.0).round() / 100.0).to_string()
}

fn locator(source: &str, page: PageNumber, block: Option<usize>) -> Result<String> {
    let invalid =
        || Error::Option(format!("no locator for page {} of {source}", page.get()).into());
    let page = PageNo::new(page.get()).ok_or_else(invalid)?;
    let part = match block {
        None => Part::Page { page },
        Some(index) => Part::Block {
            page,
            block: u32::try_from(index + 1)
                .ok()
                .and_then(BlockNo::new)
                .ok_or_else(invalid)?,
        },
    };
    Locator::new(source, part)
        .map(|locator| locator.to_string())
        .map_err(|error| Error::Option(format!("no locator for {source:?}: {error}").into()))
}

fn same_columns(before: &[Rect], after: &[Rect]) -> bool {
    let overlap = |a: &Rect, b: &Rect| a.x1().min(b.x1()) - a.x0().max(b.x0());
    before.len() == after.len()
        && after.iter().enumerate().all(|(index, column)| {
            let own = overlap(column, &before[index]);
            own > 0.0
                && before
                    .iter()
                    .enumerate()
                    .all(|(other, earlier)| other == index || overlap(column, earlier) < own)
        })
}

fn is_furniture(kind: BlockKind) -> bool {
    matches!(kind, BlockKind::RunningHeader | BlockKind::RunningFooter)
}

fn kind_name(kind: BlockKind) -> &'static str {
    match kind {
        BlockKind::Heading { .. } => "heading",
        BlockKind::Paragraph => "paragraph",
        BlockKind::BulletList => "bullet_list",
        BlockKind::OrderedList => "ordered_list",
        BlockKind::Table => "table",
        BlockKind::CodeBlock => "code_block",
        BlockKind::Figure => "figure",
        BlockKind::RunningHeader => "running_header",
        BlockKind::RunningFooter => "running_footer",
    }
}

fn mode_name(mode: AnalysisMode) -> &'static str {
    match mode {
        AnalysisMode::DocumentWide => "document_wide",
        AnalysisMode::PriorPages => "prior_pages",
        AnalysisMode::PageLocal => "page_local",
    }
}
