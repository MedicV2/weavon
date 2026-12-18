use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU32;
use std::path::Path;

use weavon::ast::json::{DEFAULT_MAX_DEPTH, JsonKind, JsonValue, parse_value};
use weavon::formats::format_from_extension;
use weavon::locator::{BlockNo, Locator, PageNo, Part, RowNo};
use weavon::shared::archive_timestamp;
use weavon::{Context, Error, FormatId, Limits, Result};
use weavon_archive::zip::ArchiveLimits;
use weavon_docx::edit::{
    Attribution, CommentAnchor, DocxComment, DocxEditError, DocxEditOutput, DocxInsert, EditScope,
    EditTarget, FillOptions, MissingKeyPolicy, ParaIdMatch, ParagraphAnchor, TemplateValue,
    TextEdit, comment_docx, edit_docx_text, fill_docx_template, index_docx, insert_docx,
};
use weavon_office::charts::{ChartKind, ChartSpec, embed_pptx_chart, embed_xlsx_range_chart};
use weavon_office::edit::{
    CellTarget, CellValue, EditError, EditOptions, EditOutcome, PptxEdit, TextTarget, XlsxEdit,
    edit_pptx, edit_xlsx,
};

const MAX_DATA_BYTES: usize = 16 << 20;

type Found<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    Docx,
    Xlsx,
    Pptx,
}

impl Format {
    pub(super) fn of(file: &str) -> Result<Self> {
        match format_from_extension(file).and_then(FormatId::from_name) {
            Some(FormatId::Docx) => Ok(Format::Docx),
            Some(FormatId::Xlsx) => Ok(Format::Xlsx),
            Some(FormatId::Pptx) => Ok(Format::Pptx),
            _ => Err(Error::Option(
                format!("{file} is not a .docx, .xlsx or .pptx file.").into(),
            )),
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Format::Docx => "DOCX",
            Format::Xlsx => "XLSX",
            Format::Pptx => "PPTX",
        })
    }
}

pub(super) enum Paragraph {
    Block(NonZeroU32),
    ParaId(u32),
}

pub(super) enum DocxTarget {
    Body,
    Part(String),
    Paragraph(Paragraph),
}

pub(super) enum CommentOn {
    Paragraph(Paragraph),
    Text { target: DocxTarget, find: String },
}

pub(super) enum Op {
    DocxReplace {
        target: DocxTarget,
        find: String,
        replace: String,
        all: bool,
        track: Option<Attribution>,
    },
    DocxComment {
        on: CommentOn,
        text: String,
        by: Attribution,
    },
    DocxParagraph {
        after: Paragraph,
        text: String,
    },
    DocxRow(DocxInsert),
    DocxFill {
        data: BTreeMap<String, TemplateValue>,
        missing: MissingKeyPolicy,
    },
    Xlsx(XlsxEdit),
    XlsxChart {
        range: CellTarget,
        spec: ChartSpec,
    },
    Pptx(PptxEdit),
    PptxChart {
        slide: PageNo,
        spec: ChartSpec,
    },
}

pub(super) fn parse(spec: &str, format: Format) -> Found<Vec<Op>> {
    let tape = parse_value(spec, DEFAULT_MAX_DEPTH)
        .map_err(|error| format!("The SPEC is not valid JSON: {error}"))?;
    let root = tape.root();
    let items: Vec<JsonValue<'_>> = match root.kind() {
        JsonKind::Array => root.items().collect(),
        _ => vec![root],
    };
    if items.is_empty() {
        return Err("The SPEC has no operation.".into());
    }
    let numbered = items.len() > 1;
    items
        .into_iter()
        .enumerate()
        .map(|(at, item)| {
            op(format, &Fields(item)).map_err(|error| {
                if numbered {
                    format!("Operation {}: {error}", at + 1)
                } else {
                    error
                }
            })
        })
        .collect()
}

fn op(format: Format, f: &Fields<'_>) -> Found<Op> {
    if !matches!(f.0.kind(), JsonKind::Object) {
        return Err("Each operation is a JSON object.".into());
    }
    let name = f.need("op")?;
    Ok(match (format, name) {
        (Format::Docx, "replace-text") => {
            f.only(&[
                "find",
                "replace",
                "all",
                "at",
                "para-id",
                "part",
                "track-changes",
                "author",
                "date",
            ])?;
            let track = if f.flag("track-changes")? {
                Some(f.attribution()?)
            } else if f.one("author")?.is_some() || f.one("date")?.is_some() {
                return Err("Give author and date only with track-changes.".into());
            } else {
                None
            };
            Op::DocxReplace {
                target: f.docx_target()?,
                find: f.owned("find")?,
                replace: f.owned("replace")?,
                all: f.flag("all")?,
                track,
            }
        }
        (Format::Docx, "comment") => {
            f.only(&["text", "author", "date", "find", "at", "para-id"])?;
            let on = match (f.text("find")?, f.paragraph()?) {
                (Some(find), paragraph) => CommentOn::Text {
                    target: paragraph.map_or(DocxTarget::Body, DocxTarget::Paragraph),
                    find: find.to_owned(),
                },
                (None, Some(paragraph)) => CommentOn::Paragraph(paragraph),
                (None, None) => return Err("Give find, at or para-id.".into()),
            };
            Op::DocxComment {
                on,
                text: f.owned("text")?,
                by: f.attribution()?,
            }
        }
        (Format::Docx, "insert-paragraph") => {
            f.only(&["text", "at", "para-id"])?;
            Op::DocxParagraph {
                after: f.paragraph()?.ok_or("Give at or para-id.")?,
                text: f.owned("text")?,
            }
        }
        (Format::Docx, "insert-table-row") => {
            f.only(&["table", "after-row", "cell"])?;
            Op::DocxRow(DocxInsert::TableRow {
                table: f.positive("table")?,
                after_row: f.number("after-row")?.ok_or("Give after-row.")?,
                cells: f.texts("cell")?,
            })
        }
        (Format::Docx, "fill") => {
            f.only(&["data", "missing"])?;
            let missing = match f.text("missing")? {
                None | Some("error") => MissingKeyPolicy::Error,
                Some("keep") => MissingKeyPolicy::Keep,
                Some("empty") => MissingKeyPolicy::Empty,
                Some(other) => {
                    return Err(format!("missing is {other}, not error, keep or empty."));
                }
            };
            Op::DocxFill {
                data: f.fill_data()?,
                missing,
            }
        }
        (Format::Xlsx, "set-cell") => {
            f.only(&["at", "value", "type"])?;
            Op::Xlsx(XlsxEdit::SetCells {
                target: f.cells()?,
                values: vec![vec![f.cell_value()?]],
            })
        }
        (Format::Xlsx, "replace-text") => {
            f.only(&["at", "find", "replace", "all"])?;
            Op::Xlsx(XlsxEdit::ReplaceText {
                target: f.cells()?,
                find: f.owned("find")?,
                replace: f.owned("replace")?,
                all: f.flag("all")?,
            })
        }
        (Format::Xlsx, "insert-row" | "delete-row") => {
            f.only(&["sheet", "row", "count"])?;
            let sheet = f.owned("sheet")?;
            let at =
                RowNo::new(f.positive("row")?.get()).ok_or("The row is after the last row.")?;
            let count = f.number("count")?.map_or(Ok(NonZeroU32::MIN), |count| {
                NonZeroU32::new(count).ok_or("count is 0.")
            })?;
            Op::Xlsx(match name {
                "insert-row" => XlsxEdit::InsertRows { sheet, at, count },
                _ => XlsxEdit::DeleteRows { sheet, at, count },
            })
        }
        (Format::Xlsx, "chart") => {
            f.only(&["at", "type", "title"])?;
            let mut spec = ChartSpec::new(chart_kind(f.need("type")?)?);
            spec.title = f.text("title")?.map(str::to_owned);
            Op::XlsxChart {
                range: f.cells()?,
                spec,
            }
        }
        (Format::Pptx, "replace-text") => {
            f.only(&[
                "find",
                "replace",
                "all",
                "at",
                "slide",
                "shape",
                "paragraph",
                "notes",
            ])?;
            Op::Pptx(PptxEdit::ReplaceText {
                target: f.text_target()?,
                find: f.owned("find")?,
                replace: f.owned("replace")?,
                all: f.flag("all")?,
            })
        }
        (Format::Pptx, "insert-slide") => {
            f.only(&["slide", "title", "body"])?;
            Op::Pptx(PptxEdit::InsertSlide {
                to: f.slide()?,
                title: f.owned("title")?,
                body: f.texts("body")?,
            })
        }
        (Format::Pptx, "chart") => {
            f.only(&["slide", "spec"])?;
            Op::PptxChart {
                slide: f.slide()?,
                spec: ChartSpec::parse_block(f.need("spec")?, &Limits::default())
                    .map_err(|error| error.to_string())?,
            }
        }
        _ => return Err(format!("{format} files have no operation {name}.")),
    })
}

fn chart_kind(name: &str) -> Found<ChartKind> {
    Ok(match name {
        "bar" | "column" => ChartKind::Column,
        "hbar" => ChartKind::Bar,
        "line" => ChartKind::Line,
        "area" => ChartKind::Area,
        "pie" => ChartKind::Pie,
        "scatter" => ChartKind::Scatter,
        _ => {
            return Err(format!(
                "type is {name}, not bar, hbar, line, area, pie or scatter."
            ));
        }
    })
}

fn locator_part(text: &str) -> Found<Part> {
    format!("edit#{text}")
        .parse::<Locator>()
        .map(|locator| locator.part().clone())
        .map_err(|error| format!("{text}: {error}"))
}

struct Fields<'t>(JsonValue<'t>);

impl<'t> Fields<'t> {
    fn only(&self, keys: &[&str]) -> Found<()> {
        match self
            .0
            .entries()
            .find(|(key, _)| *key != "op" && !keys.contains(key))
        {
            None => Ok(()),
            Some((key, _)) => Err(format!(
                "The operation has no field {key}. Its fields are {}.",
                keys.join(", ")
            )),
        }
    }

    fn one(&self, key: &str) -> Found<Option<JsonValue<'t>>> {
        let mut found = self.0.entries().filter(|(name, _)| *name == key);
        let first = found.next().map(|(_, value)| value);
        match found.next() {
            None => Ok(first),
            Some(_) => Err(format!("Give {key} once.")),
        }
    }

    fn text(&self, key: &str) -> Found<Option<&'t str>> {
        self.one(key)?
            .map(|value| value.as_str().ok_or_else(|| format!("{key} is not text.")))
            .transpose()
    }

    fn need(&self, key: &str) -> Found<&'t str> {
        self.text(key)?.ok_or_else(|| format!("Give {key}."))
    }

    fn owned(&self, key: &str) -> Found<String> {
        self.need(key).map(str::to_owned)
    }

    fn number(&self, key: &str) -> Found<Option<u32>> {
        let Some(value) = self.one(key)? else {
            return Ok(None);
        };
        match value.kind() {
            JsonKind::Number(raw) | JsonKind::String(raw) => raw.parse().map(Some).ok(),
            _ => None,
        }
        .ok_or_else(|| format!("{key} is not a whole number."))
    }

    fn positive(&self, key: &str) -> Found<NonZeroU32> {
        let number = self.number(key)?.ok_or_else(|| format!("Give {key}."))?;
        NonZeroU32::new(number).ok_or_else(|| format!("{key} is 0, and it counts from 1."))
    }

    fn flag(&self, key: &str) -> Found<bool> {
        match self.one(key)?.map(|value| value.kind()) {
            None => Ok(false),
            Some(JsonKind::Bool(flag)) => Ok(flag),
            Some(_) => Err(format!("{key} is not true or false.")),
        }
    }

    fn texts(&self, key: &str) -> Found<Vec<String>> {
        let mut texts = Vec::new();
        for (_, value) in self.0.entries().filter(|(name, _)| *name == key) {
            let items: Vec<JsonValue<'t>> = match value.kind() {
                JsonKind::Array => value.items().collect(),
                _ => vec![value],
            };
            for item in items {
                let text = item.as_str().ok_or_else(|| format!("{key} is not text."))?;
                texts.push(text.to_owned());
            }
        }
        Ok(texts)
    }

    fn slide(&self) -> Found<PageNo> {
        let number = self.number("slide")?.ok_or("Give slide.")?;
        PageNo::new(number).ok_or_else(|| "slide is 0, and it counts from 1.".into())
    }

    fn docx_target(&self) -> Found<DocxTarget> {
        Ok(match (self.paragraph()?, self.text("part")?) {
            (Some(_), Some(_)) => return Err("Give one of at, para-id and part.".into()),
            (Some(paragraph), None) => DocxTarget::Paragraph(paragraph),
            (None, Some(part)) => DocxTarget::Part(part.to_owned()),
            (None, None) => DocxTarget::Body,
        })
    }

    fn attribution(&self) -> Found<Attribution> {
        let author = self.need("author")?;
        match self.text("date")? {
            Some(date) => Attribution::new(author, date),
            None => Attribution::at_unix_time(author, archive_timestamp(&mut Context::native())),
        }
        .map_err(|error| error.to_string())
    }

    fn paragraph(&self) -> Found<Option<Paragraph>> {
        match (self.text("at")?, self.text("para-id")?) {
            (Some(_), Some(_)) => Err("Give at or para-id, not both.".into()),
            (Some(at), None) => match locator_part(at)? {
                Part::DocBlock { block } => NonZeroU32::new(block.get()),
                _ => None,
            }
            .map(|block| Some(Paragraph::Block(block)))
            .ok_or_else(|| format!("{at} is not a paragraph block such as b12.")),
            (None, Some(id)) => u32::from_str_radix(id, 16)
                .map(|id| Some(Paragraph::ParaId(id)))
                .map_err(|_| format!("{id} is not a w14:paraId of hex digits.")),
            (None, None) => Ok(None),
        }
    }

    fn cells(&self) -> Found<CellTarget> {
        let at = self.need("at")?;
        let range = match at.rsplit_once('/') {
            Some((sheet, cells)) => {
                let sheet = sheet.replace('#', "%23");
                if cells.contains(':') {
                    format!("{sheet}/{cells}")
                } else {
                    format!("{sheet}/{cells}:{cells}")
                }
            }
            None => at.to_owned(),
        };
        match locator_part(&range)? {
            part @ Part::Range { .. } => Ok(CellTarget::Part(part)),
            _ => Err(format!(
                "{at} is not a cell or a range such as Data/B2 or Data/A1:C9."
            )),
        }
    }

    fn text_target(&self) -> Found<TextTarget> {
        let shape_given = ["slide", "shape", "paragraph", "notes"]
            .iter()
            .any(|key| self.0.entries().any(|(name, _)| name == *key));
        match self.text("at")? {
            Some(_) if shape_given => Err("Give at, or slide and shape, not both.".into()),
            Some(at) => locator_part(at).map(TextTarget::Part),
            None => Ok(TextTarget::Shape {
                slide: self.slide()?,
                shape: self
                    .number("shape")?
                    .ok_or("Give at, or slide and shape.")?,
                paragraph: self
                    .number("paragraph")?
                    .map(|number| {
                        BlockNo::new(number).ok_or("paragraph is 0, and it counts from 1.")
                    })
                    .transpose()?,
                notes: self.flag("notes")?,
            }),
        }
    }

    fn cell_value(&self) -> Found<CellValue> {
        let value = self.one("value")?.map(|value| value.kind());
        Ok(match (self.text("type")?, value) {
            (Some("empty"), None) | (None, Some(JsonKind::Null)) => CellValue::Empty,
            (_, None) => return Err("Give value.".into()),
            (Some("text") | None, Some(JsonKind::String(text)))
            | (Some("text"), Some(JsonKind::Number(text))) => CellValue::Text(text.to_owned()),
            (Some("number") | None, Some(JsonKind::Number(text)))
            | (Some("number"), Some(JsonKind::String(text))) => CellValue::Number(
                text.parse()
                    .map_err(|_| format!("value {text} is not a number."))?,
            ),
            (Some("bool") | None, Some(JsonKind::Bool(flag))) => CellValue::Bool(flag),
            (Some("bool"), Some(JsonKind::String("true"))) => CellValue::Bool(true),
            (Some("bool"), Some(JsonKind::String("false"))) => CellValue::Bool(false),
            (Some("formula"), Some(JsonKind::String(text))) => CellValue::Formula(text.to_owned()),
            (Some(kind), _) => return Err(format!("The value is not of type {kind}.")),
            (None, Some(_)) => {
                return Err("value is not text, a number, true, false or null.".into());
            }
        })
    }

    fn fill_data(&self) -> Found<BTreeMap<String, TemplateValue>> {
        let value = self.one("data")?.ok_or("Give data.")?;
        let JsonKind::String(path) = value.kind() else {
            return template_map(value);
        };
        let bytes =
            super::read(Path::new(path), MAX_DATA_BYTES).map_err(|error| error.to_string())?;
        let text = std::str::from_utf8(&bytes).map_err(|_| format!("{path} is not UTF-8 text."))?;
        let tape = parse_value(text, DEFAULT_MAX_DEPTH)
            .map_err(|error| format!("{path} is not valid JSON: {error}"))?;
        template_map(tape.root())
    }
}

fn template_map(value: JsonValue<'_>) -> Found<BTreeMap<String, TemplateValue>> {
    if !matches!(value.kind(), JsonKind::Object) {
        return Err("The fill data is not a JSON object.".into());
    }
    value
        .entries()
        .map(|(key, value)| Ok((key.to_owned(), template_value(value)?)))
        .collect()
}

fn template_value(value: JsonValue<'_>) -> Found<TemplateValue> {
    Ok(match value.kind() {
        JsonKind::Null => TemplateValue::Null,
        JsonKind::Bool(flag) => TemplateValue::Bool(flag),
        JsonKind::Number(text) | JsonKind::String(text) => TemplateValue::Text(text.to_owned()),
        JsonKind::Array => {
            TemplateValue::List(value.items().map(template_map).collect::<Found<_>>()?)
        }
        JsonKind::Object => TemplateValue::Map(template_map(value)?),
    })
}

impl DocxTarget {
    fn target(&self, bytes: &[u8], source: &str) -> Found<EditTarget> {
        Ok(match self {
            DocxTarget::Body => EditTarget::WholeDocument(EditScope::Body),
            DocxTarget::Part(part) => EditTarget::Part(part.clone()),
            DocxTarget::Paragraph(paragraph) => paragraph.target(bytes, source)?,
        })
    }
}

impl Paragraph {
    fn text_sha256(id: u32, bytes: &[u8], source: &str) -> Found<weavon::revision::Sha256Digest> {
        let index = index_docx(bytes, source, ArchiveLimits::default())
            .map_err(|error| error.to_string())?;
        match index.para_id(id) {
            ParaIdMatch::Unique(paragraph) => Ok(paragraph.text_sha256),
            _ => Err(format!("No one paragraph has the w14:paraId {id:08X}.")),
        }
    }

    fn target(&self, bytes: &[u8], source: &str) -> Found<EditTarget> {
        Ok(match *self {
            Paragraph::Block(block) => EditTarget::Block(block),
            Paragraph::ParaId(para_id) => EditTarget::ParaId {
                para_id,
                expect_text_sha256: Self::text_sha256(para_id, bytes, source)?,
            },
        })
    }

    fn anchor(&self, bytes: &[u8], source: &str) -> Found<ParagraphAnchor> {
        Ok(match *self {
            Paragraph::Block(block) => ParagraphAnchor::Block(block),
            Paragraph::ParaId(para_id) => ParagraphAnchor::ParaId {
                para_id,
                expect_text_sha256: Self::text_sha256(para_id, bytes, source)?,
            },
        })
    }
}

pub(super) fn apply(op: &Op, bytes: &[u8], source: &str) -> Found<Vec<u8>> {
    let limits = ArchiveLimits::default();
    let options = EditOptions::new(source);
    let docx = |result: std::result::Result<DocxEditOutput, DocxEditError>| {
        result
            .map(|output| output.bytes)
            .map_err(|error| error.to_string())
    };
    let office = |result: std::result::Result<EditOutcome, EditError>| {
        result
            .map(EditOutcome::into_bytes)
            .map_err(|error| error.to_string())
    };
    match op {
        Op::DocxReplace {
            target,
            find,
            replace,
            all,
            track,
        } => {
            let target = target.target(bytes, source)?;
            let mut edit = TextEdit::new(target, find, replace).with_replace_all(*all);
            edit.track.clone_from(track);
            docx(edit_docx_text(bytes, source, &edit, limits))
        }
        Op::DocxComment { on, text, by } => {
            let anchor = match on {
                CommentOn::Paragraph(paragraph) => {
                    CommentAnchor::Paragraph(paragraph.anchor(bytes, source)?)
                }
                CommentOn::Text { target, find } => CommentAnchor::Text {
                    target: target.target(bytes, source)?,
                    find: find.clone(),
                },
            };
            let comment = DocxComment::new(anchor, text.as_str(), by.clone());
            docx(comment_docx(bytes, source, &comment, limits))
        }
        Op::DocxParagraph { after, text } => {
            let insert = DocxInsert::Paragraph {
                after: after.anchor(bytes, source)?,
                text: text.clone(),
            };
            docx(insert_docx(bytes, source, &insert, limits))
        }
        Op::DocxRow(insert) => docx(insert_docx(bytes, source, insert, limits)),
        Op::DocxFill { data, missing } => {
            let fill = FillOptions::default().with_missing(*missing);
            docx(fill_docx_template(bytes, source, data, &fill, limits))
        }
        Op::Xlsx(edit) => office(edit_xlsx(bytes, edit, &options)),
        Op::XlsxChart { range, spec } => {
            office(embed_xlsx_range_chart(bytes, range, spec, &options))
        }
        Op::Pptx(edit) => office(edit_pptx(bytes, edit, &options)),
        Op::PptxChart { slide, spec } => {
            office(embed_pptx_chart(bytes, *slide, None, spec, &options))
        }
    }
}
