use std::num::NonZeroU32;

use weavon_archive::xml::Splice;
use weavon_ast::{Attr, Block, Pandoc};
use weavon_core::locator::{PageNo, Part};
use weavon_core::revision::{EditChange, Sha256Digest};
use weavon_core::{BinaryWriter, Context, Limits, PureHost, WriterOptions};

use super::deck::Deck;
use super::read_deck;
use crate::charts::xml;
use crate::charts::{ChartFrame, ChartSpec};
use crate::edit::markup;
use crate::edit::opc::{ContentTypes, Rels, free_number, next_shape_id, refuse_strict};
use crate::edit::session::{Parts, Session};
use crate::edit::tree::Vocab;
use crate::edit::types::{
    EditError, EditErrorKind, EditOptions, EditOutcome, EditResult, parse_error, verify_failed,
};
use crate::pptx::PptxWriter;

const DATA_SHEET: &str = "Sheet1";

/// Adds the chart of `spec` to slide `slide`. The data table goes into a
/// workbook that the presentation embeds, so a presentation program can
/// edit the data. `frame: None` puts the chart in the middle of the slide.
///
/// # Errors
///
/// Returns an [`EditError`] with a stable code, for example `E_NOT_FOUND`
/// for a slide that does not exist, or `E_UNSUPPORTED_EDIT` for a Strict
/// OOXML file.
pub fn embed_pptx_chart(
    bytes: &[u8],
    slide: PageNo,
    frame: Option<ChartFrame>,
    spec: &ChartSpec,
    options: &EditOptions,
) -> Result<EditOutcome, EditError> {
    embed(bytes, slide, frame, spec, options).map_err(|error| error.in_source(options.source_id()))
}

/// Returns a new presentation with one slide that holds the chart.
///
/// # Errors
///
/// Returns an [`EditError`] with a stable code, for example
/// `E_INVALID_VALUE` for a chart that [`ChartSpec::validate`] refuses.
pub fn build_pptx_with_chart(spec: &ChartSpec, limits: &Limits) -> Result<Vec<u8>, EditError> {
    spec.validate(limits)?;
    let mut context = Context::new(Box::new(PureHost::default()));
    context.limits = *limits;
    let blank = Pandoc {
        blocks: vec![Block::Div(Box::new((Attr::default(), Vec::new())))],
        ..Pandoc::default()
    };
    let deck = PptxWriter
        .write(&blank, &WriterOptions::default(), &mut context)
        .map_err(|error| EditError::new(EditErrorKind::Limit, error.message()))?;
    let first = PageNo::new(1).ok_or_else(|| parse_error("The presentation has no slide 1"))?;
    let options = EditOptions::new("chart.pptx").with_limits(*limits);
    Ok(embed_pptx_chart(&deck, first, None, spec, &options)?.into_bytes())
}

fn embed(
    bytes: &[u8],
    page: PageNo,
    frame: Option<ChartFrame>,
    spec: &ChartSpec,
    options: &EditOptions,
) -> EditResult<EditOutcome> {
    spec.validate(options.limits())?;
    let mut session = Session::open(bytes, options, Some(&Part::Page { page }))?;
    let deck = Deck::open(&mut session.parts)?;
    refuse_strict(&deck.presentation)?;
    let slide = deck.slide(page)?.clone();
    let frame = frame.unwrap_or_else(|| default_frame(deck.slide_size()));
    let parts = &mut session.parts;
    let types = ContentTypes::load(parts)?;
    let number = free_number(parts, &types, |n| {
        vec![
            format!("ppt/charts/chart{n}.xml"),
            format!("ppt/embeddings/Microsoft_Excel_Worksheet{n}.xlsx"),
        ]
    })?;
    let chart = format!("ppt/charts/chart{number}.xml");
    let embedding = format!("ppt/embeddings/Microsoft_Excel_Worksheet{number}.xlsx");
    let at = xml::top_left().ok_or_else(|| parse_error("The sheet has no cell A1"))?;
    let placed = xml::place(spec, DATA_SHEET, at)?;
    let workbook = xml::workbook(DATA_SHEET, &xml::table(spec))
        .map_err(crate::edit::session::archive_error)?;
    parts.add(&embedding, workbook)?;
    parts.add(
        &chart,
        xml::chart_space(spec, &placed, Some("rId1")).into_bytes(),
    )?;
    Rels::load(parts, &chart)?.append(parts, "rId1", &xml::rel_type("package"), &embedding)?;
    let new_types = [
        (chart.as_str(), xml::CHART_TYPE),
        (embedding.as_str(), xml::WORKBOOK_TYPE),
    ];
    let types_bytes = markup::apply(&types.part.bytes, vec![types.add(&new_types)])?;
    parts.replace(&types.part, types_bytes)?;
    let slide_rels = Rels::load(parts, &slide.path)?;
    let rel_id = slide_rels.fresh_id()?;
    slide_rels.append(parts, &rel_id, &xml::rel_type("chart"), &chart)?;
    let part = parts.xml(&slide.path)?;
    let tree = part.tree();
    let tree_node = tree
        .child(0, Vocab::Presentation, "cSld")
        .and_then(|common| tree.child(common, Vocab::Presentation, "spTree"))
        .ok_or_else(|| parse_error(format!("Slide {page} has no shape tree")))?;
    let shape = xml::graphic_frame(
        &tree.sibling_name(tree_node, ""),
        next_shape_id(&tree)?,
        frame,
        &rel_id,
    )
    .into_bytes();
    let splice = match tree.child(tree_node, Vocab::Presentation, "extLst") {
        Some(ext) => {
            let at = tree.outer(ext).start;
            Splice {
                range: at..at,
                bytes: shape,
            }
        }
        None => markup::append_child(&tree, tree_node, &shape),
    };
    let slide_bytes = markup::apply(&part.bytes, vec![splice])?;
    let before = Sha256Digest::of(&part.bytes);
    let after = Sha256Digest::of(&slide_bytes);
    parts.replace(&part, slide_bytes)?;
    let locator = session.locator(Part::Page { page })?;
    session.changes.push(EditChange::Replaced {
        locator,
        before,
        after,
    });
    session.finish(read_deck, bytes, |output, limits| {
        check(output, limits, &slide.path, &rel_id, &chart, &embedding)
    })
}

fn default_frame(size: (u64, u64)) -> ChartFrame {
    let emu = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
    let positive = |value: u64| NonZeroU32::new(emu(value)).unwrap_or(NonZeroU32::MIN);
    let (cx, cy) = size;
    ChartFrame::new(
        emu(cx / 12),
        emu(cy / 6),
        positive(cx / 12 * 10),
        positive(cy / 3 * 2),
    )
}

fn check(
    output: &[u8],
    limits: &Limits,
    slide: &str,
    rel_id: &str,
    chart: &str,
    embedding: &str,
) -> EditResult<()> {
    let mut parts = Parts::open(output, limits)?;
    if parts.xml(chart)?.tree().local(0) != "chartSpace" {
        return Err(verify_failed(format!("The part {chart} is not a chart")));
    }
    let slide_rels = Rels::load(&mut parts, slide)?;
    let named = slide_rels
        .get(rel_id)
        .and_then(|rel| slide_rels.target(rel));
    if named.as_deref() != Some(chart) {
        return Err(verify_failed(format!(
            "The slide {slide} does not name the chart {chart}"
        )));
    }
    let chart_rels = Rels::load(&mut parts, chart)?;
    let data = chart_rels.first("package").map(|(_, path)| path);
    if data.as_deref() != Some(embedding) || !parts.has(embedding) {
        return Err(verify_failed(format!(
            "The chart {chart} does not name the workbook {embedding}"
        )));
    }
    Ok(())
}
