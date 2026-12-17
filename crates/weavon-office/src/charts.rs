//! Live, editable DrawingML charts in PPTX and XLSX files.
//!
//! A [`ChartSpec`] holds the kind, the titles, the categories and the
//! series of a chart. [`ChartSpec::parse_block`] reads one from the text of
//! a fenced `chart` block of `x_charts` or from a Vega-Lite specification
//! with inline data.
//!
//! A chart part by ECMA-376 Part 1 holds the data and the formulas that
//! name the cells of the data, so a spreadsheet or presentation program can
//! edit the chart and its data. In a workbook, the data table goes into
//! cells of the sheet, and the chart goes to the right of the data. On a
//! slide, the data table goes into an embedded workbook.
//!
//! Each embed function is an edit by [`crate::edit`]. It copies each other
//! archive entry byte for byte, opens the result again to check it, and
//! returns an [`EditOutcome`](crate::edit::EditOutcome). Each build function
//! makes a new package and embeds the chart in it.
//!
//! ```
//! use weavon_core::Limits;
//! use weavon_office::charts::{ChartSpec, build_xlsx_with_chart};
//!
//! let block = "type: bar\nlabels: [Q1, Q2]\nseries:\n  - name: Revenue\n    values: [12, 19]";
//! let spec = ChartSpec::parse_block(block, &Limits::default())?;
//! let xlsx = build_xlsx_with_chart(&spec, "Sales", &Limits::default())?;
//! assert!(xlsx.starts_with(b"PK"));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod model;
mod parse;
#[cfg(test)]
mod tests;
mod value;
pub(crate) mod xml;

pub use crate::edit::pptx::chart::{build_pptx_with_chart, embed_pptx_chart};
pub use crate::edit::xlsx::chart::{
    build_xlsx_with_chart, embed_xlsx_chart, embed_xlsx_range_chart,
};
pub use model::{
    ChartError, ChartErrorKind, ChartFrame, ChartGrouping, ChartKind, ChartSeries, ChartSpec,
    LegendPosition,
};
