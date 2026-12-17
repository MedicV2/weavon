//! Pure-Rust TrueType/OpenType font parsing, subsetting, bidi, line breaking,
//! and minimal Arabic shaping for Weavon's embedded PDF engine and SVG renderer.
//!
//! The main types:
//!
//! - [`Face`] parses a font that borrows its bytes, and [`FaceData`] owns
//!   them.
//! - [`Collection`] lists the faces of a font collection (`.ttc`, `.otc`)
//!   and selects a face by [`FaceStyle`].
//! - [`subset`] writes a compact TrueType or CID-keyed CFF subset with the
//!   PDF `/ToUnicode` CMap and `/W` widths.
//! - [`reorder_bidi`], [`line_break_opportunities`] and [`shape`] prepare
//!   text for layout.
//!
//! All parsing checks its bounds. Damaged fonts give errors, never panics.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

mod bidi;
mod cff;
mod collection;
mod error;
mod face;
mod facedata;
mod fallback;
mod nfc;
mod otl;
mod reader;
mod shape;
mod subset;
mod text;

pub use collection::{Collection, FaceStyle};
pub use error::{FontError, FontLimits};
pub use face::{
    CidSystemInfo, CoverageSummary, Face, GlyphId, OutlineFormat, PathSink, Rect, VMetrics,
};
pub use facedata::FaceData;
pub use fallback::{
    FallbackChain, FallbackEntry, FallbackTier, ScriptId, grapheme_clusters, is_cluster_visible,
};
pub use nfc::normalize_nfc;
pub use shape::{FontStack, ShapedGlyph, ShapedRun, mirror_bidi_char, shape};
pub use subset::{GidMap, GlyphSet, SubsetFont, SubsetFormat, subset, to_unicode_cmap};
pub use text::{
    BidiRun, BreakOpportunity, Direction, LineBreakStrictness, WordBreak, is_indivisible_pair,
    is_no_line_end, is_no_line_start, line_break_opportunities, line_break_opportunities_with,
    needs_complex_shaper, paragraph_direction, reorder_bidi,
};

#[cfg(test)]
mod tests;
