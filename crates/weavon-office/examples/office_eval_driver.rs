//! Runs the PPTX and XLSX cases of the Office edit gate through
//! `weavon_office::edit`, and writes each edited file to `OUTPUTS/ID.EXT`.
//!
//! Usage: `office_eval_driver CORPUS OUTPUTS`. CORPUS is the folder that
//! `tools/evals/office_edit_corpus.py generate` writes. The program prints
//! one line for each refused case and a last line with the counts. Check
//! the outputs with `office_edit_corpus.py verify CORPUS OUTPUTS`.

use std::io::Write as _;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use serde_json::Value;
use weavon_core::locator::{Locator, PageNo, Part, RowNo};
use weavon_office::charts::{
    ChartKind, ChartSeries, ChartSpec, embed_pptx_chart, embed_xlsx_range_chart,
};
use weavon_office::edit::{
    CellTarget, CellValue, EditOptions, PptxEdit, TextTarget, XlsxEdit, edit_pptx, edit_xlsx,
};

type Failure = String;

enum Op {
    PptxReplace,
    PptxInsertSlide,
    PptxChart(ChartKind),
    XlsxReplace,
    XlsxSetCell,
    XlsxInsertRow,
    XlsxChart(ChartKind),
}

impl Op {
    fn parse(name: &str) -> Option<Op> {
        let chart = |kind: &str| match kind {
            "bar" => Some(ChartKind::Column),
            "line" => Some(ChartKind::Line),
            "area" => Some(ChartKind::Area),
            "pie" => Some(ChartKind::Pie),
            "scatter" => Some(ChartKind::Scatter),
            _ => None,
        };
        match name {
            "pptx.replace_text" => Some(Op::PptxReplace),
            "pptx.insert_slide" => Some(Op::PptxInsertSlide),
            "xlsx.replace_text" => Some(Op::XlsxReplace),
            "xlsx.set_cell" => Some(Op::XlsxSetCell),
            "xlsx.insert_row" => Some(Op::XlsxInsertRow),
            _ => name
                .strip_prefix("pptx.insert_chart.")
                .and_then(chart)
                .map(Op::PptxChart)
                .or_else(|| {
                    name.strip_prefix("xlsx.insert_chart.")
                        .and_then(chart)
                        .map(Op::XlsxChart)
                }),
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let (Some(corpus), Some(outputs)) = (args.get(1), args.get(2)) else {
        return Err("usage: office_eval_driver CORPUS OUTPUTS".into());
    };
    let (corpus, outputs) = (PathBuf::from(corpus), PathBuf::from(outputs));
    let cases: Value = serde_json::from_slice(&std::fs::read(corpus.join("cases.json"))?)?;
    std::fs::create_dir_all(&outputs)?;
    let mut out = std::io::stdout().lock();
    let (mut written, mut refused) = (0, 0);
    for record in cases["records"].as_array().into_iter().flatten() {
        let (id, name) = (text(&record["id"])?, text(&record["op"])?);
        let Some(op) = Op::parse(name) else {
            continue;
        };
        let input = corpus.join(text(&record["inputs"][0]["path"])?);
        match run(&op, &record["params"], &input) {
            Ok(bytes) => {
                std::fs::write(outputs.join(file_name(&record["output"])?), bytes)?;
                written += 1;
            }
            Err(failure) => {
                writeln!(out, "{id} ({name}): {failure}")?;
                refused += 1;
            }
        }
    }
    writeln!(out, "office driver: {written} written, {refused} refused")?;
    Ok(())
}

fn run(op: &Op, params: &Value, input: &Path) -> Result<Vec<u8>, Failure> {
    let bytes = std::fs::read(input).map_err(fault)?;
    let options = EditOptions::new(input.display().to_string());
    let outcome = match op {
        Op::PptxReplace => {
            let edit = PptxEdit::ReplaceText {
                target: TextTarget::Shape {
                    slide: slide(params)?,
                    shape: param(params, "shape")?.parse().map_err(fault)?,
                    paragraph: None,
                    notes: false,
                },
                find: param(params, "old")?.to_owned(),
                replace: param(params, "new")?.to_owned(),
                all: false,
            };
            edit_pptx(&bytes, &edit, &options)
        }
        Op::PptxChart(kind) => {
            let spec = chart_spec(*kind, &params["chart"])?;
            embed_pptx_chart(&bytes, slide(params)?, None, &spec, &options)
        }
        Op::XlsxSetCell => {
            let value = cell_value(param(params, "type")?, param(params, "value")?)?;
            let target = cells(
                param(params, "sheet")?,
                param(params, "cell")?,
                param(params, "cell")?,
            )?;
            edit_xlsx(
                &bytes,
                &XlsxEdit::SetCells {
                    target,
                    values: vec![vec![value]],
                },
                &options,
            )
        }
        Op::XlsxInsertRow => return insert_row(&bytes, params, &options),
        Op::XlsxChart(kind) => {
            let mut spec = ChartSpec::new(*kind);
            spec.title = Some(param(params, "title")?.to_owned());
            let target = locator_part(&format!(
                "{}/{}",
                param(params, "sheet")?,
                param(params, "range")?
            ))?;
            embed_xlsx_range_chart(&bytes, &CellTarget::Part(target), &spec, &options)
        }
        Op::XlsxReplace => {
            let cell = param(params, "cell")?;
            let target = cells(param(params, "sheet")?, cell, cell)?;
            edit_xlsx(
                &bytes,
                &XlsxEdit::ReplaceText {
                    target,
                    find: param(params, "old")?.to_owned(),
                    replace: param(params, "new")?.to_owned(),
                    all: false,
                },
                &options,
            )
        }
        Op::PptxInsertSlide => {
            let to = params["after"]
                .as_u64()
                .and_then(|after| u32::try_from(after + 1).ok())
                .and_then(PageNo::new)
                .ok_or("no slide position")?;
            let body = params["body"]
                .as_array()
                .ok_or("no body")?
                .iter()
                .map(|line| text(line).map(str::to_owned))
                .collect::<Result<_, _>>()?;
            edit_pptx(
                &bytes,
                &PptxEdit::InsertSlide {
                    to,
                    title: param(params, "title")?.to_owned(),
                    body,
                },
                &options,
            )
        }
    };
    outcome.map(|outcome| outcome.into_bytes()).map_err(fault)
}

fn insert_row(bytes: &[u8], params: &Value, options: &EditOptions) -> Result<Vec<u8>, Failure> {
    let sheet = param(params, "sheet")?;
    let at = params["at"]
        .as_u64()
        .and_then(|at| u32::try_from(at).ok())
        .ok_or("no row")?;
    let insert = XlsxEdit::InsertRows {
        sheet: sheet.to_owned(),
        at: RowNo::new(at).ok_or("row 0")?,
        count: NonZeroU32::MIN,
    };
    let inserted = edit_xlsx(bytes, &insert, options).map_err(fault)?;
    let values: Vec<&str> = params["values"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let row: Vec<CellValue> = values
        .iter()
        .enumerate()
        .map(|(at, value)| {
            if at == 0 {
                Ok(CellValue::Text((*value).to_owned()))
            } else {
                cell_value("number", value)
            }
        })
        .collect::<Result<_, _>>()?;
    let target = cells(sheet, &format!("A{at}"), &format!("D{at}"))?;
    let set = XlsxEdit::SetCells {
        target,
        values: vec![row],
    };
    edit_xlsx(inserted.bytes(), &set, options)
        .map(|outcome| outcome.into_bytes())
        .map_err(fault)
}

fn chart_spec(kind: ChartKind, chart: &Value) -> Result<ChartSpec, Failure> {
    let strings = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    let numbers = |values: Vec<String>| -> Result<Vec<f64>, Failure> {
        values
            .iter()
            .map(|value| value.parse::<f64>().map_err(fault))
            .collect()
    };
    let categories = strings(&chart["categories"]);
    let mut spec = ChartSpec::new(kind);
    spec.title = chart["title"].as_str().map(str::to_owned);
    for series in chart["series"].as_array().into_iter().flatten() {
        let mut item =
            ChartSeries::new(text(&series["name"])?, numbers(strings(&series["values"]))?);
        if kind == ChartKind::Scatter {
            item.x_values = Some(numbers(categories.clone())?);
        }
        spec.series.push(item);
    }
    if kind != ChartKind::Scatter {
        spec.categories = categories;
    }
    Ok(spec)
}

fn cell_value(kind: &str, value: &str) -> Result<CellValue, Failure> {
    Ok(match kind {
        "number" => CellValue::Number(value.parse().map_err(fault)?),
        "string" => CellValue::Text(value.to_owned()),
        "boolean" => CellValue::Bool(value == "true"),
        "formula" => CellValue::Formula(value.to_owned()),
        other => return Err(format!("unknown cell type {other}")),
    })
}

fn cells(sheet: &str, first: &str, last: &str) -> Result<CellTarget, Failure> {
    locator_part(&format!("{sheet}/{first}:{last}")).map(CellTarget::Part)
}

fn locator_part(part: &str) -> Result<Part, Failure> {
    let locator: Locator = format!("case.xlsx#{part}").parse().map_err(fault)?;
    Ok(locator.part().clone())
}

fn slide(params: &Value) -> Result<PageNo, Failure> {
    let part = param(params, "part")?;
    let number = part
        .strip_prefix("ppt/slides/slide")
        .and_then(|rest| rest.strip_suffix(".xml"))
        .and_then(|number| number.parse().ok())
        .ok_or_else(|| format!("{part} is not a slide part"))?;
    PageNo::new(number).ok_or_else(|| "slide 0".to_owned())
}

fn param<'v>(params: &'v Value, key: &str) -> Result<&'v str, Failure> {
    params[key]
        .as_str()
        .ok_or_else(|| format!("the case has no text parameter {key}"))
}

fn text(value: &Value) -> Result<&str, Failure> {
    value
        .as_str()
        .ok_or_else(|| "a case field is not a string".to_owned())
}

fn file_name(output: &Value) -> Result<&str, Failure> {
    let path = text(output)?;
    Ok(path.rsplit_once('/').map_or(path, |(_, name)| name))
}

fn fault(error: impl std::fmt::Display) -> Failure {
    error.to_string()
}
