//! The page layout of the embedded engine.
//!
//! The layout walks the AST one time. It wraps text at the line break
//! opportunities of UAX #14 with the shaped widths of the embedded fonts,
//! orders each line with the bidirectional algorithm, and writes PDF
//! drawing operators for each page. Each run style is interned once in a
//! style table, and the text pieces hold a compact [`StyleId`]. Each
//! page has a background layer and a foreground layer: fills such as code
//! boxes and callouts go to the background, and text goes to the
//! foreground, so text is always on top.
//!
//! Each piece of foreground content goes into a marked-content sequence of
//! a structure element (see the `tags` module). The background layer is
//! artifact content.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::slice;
use weavon_ast::SortCold as _;

use weavon_ast::callout::{Callout, CalloutKind};
use weavon_ast::diff::{DELETION_CLASS, INSERTION_CLASS};
use weavon_ast::{
    Alignment, Attr, Block, ColWidth, Inline, ListAttributes, ListNumberDelim, ListNumberStyle,
    MathType, MetaValue, QuoteType, Row, Table, Target,
};
use weavon_core::shared::{
    sha256_hex, str_from, str_range, str_to, stringify, stringify_blocks, stringify_meta,
    text_owned,
};
use weavon_core::{CaptionPosition, Context, Diagnostic, NodePath};

use crate::{PdfResult as Result, pdf_err};
use weavon_font::{
    Direction, LineBreakStrictness, WordBreak, line_break_opportunities_with, normalize_nfc,
    paragraph_direction, reorder_bidi,
};
use weavon_highlight::{
    Color as HlColor, HighlightError, Registry as HighlightRegistry, SourceLine,
    Style as HighlightStyle, TokenType,
};
use weavon_math::layout::DisplayList;
use weavon_vector::{
    Fill as VecFill, MAX_PDF_OPS_BYTES, Paint, PdfTextEmitter, Stroke as VecStroke, TextAnchor,
    TextChunk, TextItem, emit_pdf_with_gstates_bounded, parse_svg, sample_gradient_stops,
};

use super::cjk::{self, EmphasisPosition, EmphasisStyle, TextAutospace, TextSpacingTrim};
use super::css::{
    self, AlignItems, BoxRule, BreakAfter, BreakBefore, BreakInside, ContentItem, CounterStyle,
    Display, FlexBasis, FlexDirection, FlexWrap, FontFamily, JustifyContent, LeaderKind,
    LinkPseudoPos, MarginBoxPos, MarginBoxRule, PageGroup, PageRules, Sheet, StringPolicy,
    VerticalAlign,
};
use super::font::{FamilyId, Font, Fonts, Rgb};
use super::html::{CellRole, HtmlTables};
use super::hyphen::{self, HyphenLang, Hyphens};
use super::image::{Form, Image, ImageLimit, ImageStore, fit, requested_size};
use super::inline_html::{self, Event, Tag};
use super::knuth_plass::{self, BreakConfig};
use super::latex_boundary::{self, Macros, Tex};
use super::math::{self, tex_to_text};
use super::page_import;
use super::parse_points;
use super::pdf::{
    cat_u, cat_u2, cat_us, cat2, cat3, concat_parts, push_i64, push_num, push_parts, push_pdf_op,
    push_rect, push_u64, text_string,
};
use super::presets::PdfFallbackMode;
use super::source::{BlockFormat, Edge, Pad, SourceLayout};
use super::tags::{Mark, StructTree, Tagger};
use super::{DocInfo, MAX_EMBEDDED_MAX_PAGES};

mod bidi;
mod blocks;
mod checkbox;
mod code;
mod columns;
mod divs;
mod finish;
mod fit_height;
mod flex;
mod flow;
mod headings;
mod inline_tex;
mod inlines;
mod line;
mod line_draw;
mod links;
mod lists;
mod measure;
mod media;
mod notes;
mod page_setup;
mod pages;
mod paint;
mod paragraph;
mod table;
mod table_widths;
mod text_show;
mod toc;
mod word_wrap;

pub(super) use bidi::is_rtl;
use bidi::{attr_direction, list_blocks_direction, paragraph_base_direction, visual_order};
use blocks::has_visible_piece;
#[cfg(test)]
use checkbox::checkbox_stroke_width;
use checkbox::{
    draw_text_with_checkboxes, measure_text_with_checkboxes, measure_text_with_checkboxes_dir,
};
use code::{
    code_line_number_digits, code_start_from, has_number_lines, hl_color_to_rgb, is_dark_rgb,
    token_run_style,
};
use columns::{column_gap, column_width_spec, resolve_column_widths};
#[cfg(test)]
use divs::div_style_with_base;
use divs::{is_column_div, parse_non_negative_points};
use headings::{heading_order, heading_plain_text, init_section_numbers};
use inline_tex::node_key;
use line::Formula;
pub(super) use line::{
    Align, Checkbox, CodeBox, ImageAlt, ImagePiece, Line, MathPiece, Piece, RubyPiece, RunStyle,
    Seg, SegBox, SegImage, StyleId, Typeset,
};
pub(super) use links::accepts_link;
use links::{link_target, push_bounded};
use lists::{indent, ordered_markers, split_task_item};
use media::{SvgText, image_alt, single_image};
use notes::Footnotes;
pub(super) use notes::{NotePlacement, note_placement};
use page_setup::PageCounter;
pub(super) use page_setup::{PageGeom, PageNames, Settings};
use paint::{
    fill, fill_rounded_rect, line_to, stroke_cell_edges, stroke_edges, stroke_rect,
    stroke_rect_width, stroke_rounded_rect,
};
pub(super) use paragraph::push_words;
use paragraph::push_words_with;
use table_widths::{
    BuiltTableFlows, MAX_TABLE_COLUMNS, collect_table_sections, column_widths,
    distribute_spanned_widths, estimate_table_columns, plan_table_bands, select_table_density,
    shared_widths_slice,
};
#[cfg(test)]
use word_wrap::push_char_broken_segs;
pub(super) use word_wrap::{grapheme_clusters, widest_word, wrap, wrap_with_soft_hyphens};

pub(super) const TEXT: Rgb = [0.1, 0.1, 0.12];
pub(super) const HEADING: Rgb = [0.06, 0.08, 0.12];
const MUTED: Rgb = [0.42, 0.45, 0.5];
const LINK: Rgb = [0.08, 0.34, 0.68];
const INSERTED: Rgb = [0.0, 0.47, 0.2];
const DELETED: Rgb = [0.74, 0.07, 0.2];
const QUOTE_BAR: Rgb = [0.75, 0.78, 0.82];
const CODE_FILL: Rgb = [0.95, 0.96, 0.97];
const CODE_BORDER: Rgb = [0.84, 0.86, 0.89];
const CODE_TEXT: Rgb = [0.14, 0.16, 0.2];
const PILL: Rgb = [0.92, 0.93, 0.95];
const MARK: Rgb = [1.0, 0.95, 0.55];
const TABLE_HEAD: Rgb = [0.92, 0.94, 0.97];
const GRID: Rgb = [0.8, 0.82, 0.85];
const RULE: Rgb = [0.78, 0.8, 0.83];

/// Heading sizes for an 11 pt body. Other body sizes scale them.
pub(super) const HEADING_SIZES: [f64; 6] = [22.0, 17.0, 14.0, 12.5, 11.5, 11.0];

/// The most raw HTML tag names in the warning.
const MAX_SHOWN_TAGS: usize = 8;

/// The narrowest content width that an indent leaves.
const MIN_WIDTH: f64 = 72.0;

/// The default horizontal gap between side-by-side fenced-div columns, in points.
const DEFAULT_COLUMN_GAP: f64 = 14.0;

/// The narrowest width of one side-by-side fenced-div column, in points.
const MIN_COLUMN_WIDTH: f64 = 36.0;

/// The narrowest item body width beside a list marker before stacking the
/// marker above its body.
const MIN_LIST_BODY_WIDTH: f64 = 36.0;

/// The style of one heading level.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct HeadingStyle {
    pub(super) size: f64,
    /// The line height as a multiple of the size.
    pub(super) line_height: f64,
    /// The space before and after, in points.
    pub(super) before: f64,
    pub(super) after: f64,
    pub(super) color: Rgb,
    pub(super) family: Option<FontFamily>,
    pub(super) align: Align,
    pub(super) break_before: Option<BreakBefore>,
    pub(super) break_after: Option<BreakAfter>,
    pub(super) string_set: Option<String>,
}

/// The pages and the navigation data of a finished layout.
pub(super) struct Rendered {
    pub(super) width: f64,
    pub(super) height: f64,
    /// Dimensions `(width, height)` for each page in points.
    pub(super) page_sizes: Vec<(f64, f64)>,
    /// One content stream for each page.
    pub(super) pages: Vec<String>,
    pub(super) annots: Vec<Annot>,
    pub(super) outlines: Vec<Outline>,
    /// Named destinations `(name, page_index, x, y)` sorted by name for `/Names /Dests`.
    pub(super) named_dests: Vec<(String, usize, f64, f64)>,
    /// The images, in the order of their XObject names `/Im1`, `/Im2`, ...
    pub(super) images: Vec<Image>,
    pub(super) tree: StructTree,
    /// The fonts with their used glyphs.
    pub(super) fonts: Fonts,
}

/// A link area on a page.
pub(super) struct Annot {
    pub(super) page: usize,
    pub(super) rect: [f64; 4],
    pub(super) action: Action,
    /// The text of the link, for the `/Contents` entry.
    pub(super) contents: String,
    /// The `/Link` structure element of the annotation.
    pub(super) elem: Option<usize>,
}

/// The target of a link area.
pub(super) enum Action {
    Uri(String),
    Dest { page: usize, x: f64, y: f64 },
}

/// One heading in the outline.
pub(super) struct Outline {
    pub(super) level: usize,
    pub(super) title: String,
    pub(super) page: usize,
    pub(super) x: f64,
    pub(super) y: f64,
}

enum LinkTarget {
    Uri(String),
    Anchor(String),
    Note(usize),
}

#[derive(Clone, Default)]
struct DivTextStyle {
    color: Option<Rgb>,
    bold: Option<bool>,
    italic: Option<bool>,
    family: Option<FontFamily>,
    underline: bool,
    strike: bool,
}

impl DivTextStyle {
    /// The text declarations of `rule`.
    fn of(rule: &BoxRule) -> Self {
        Self {
            color: rule.color,
            bold: rule.bold,
            italic: rule.italic,
            family: rule.family.clone(),
            underline: rule.underline,
            strike: rule.strike,
        }
    }

    fn has_any(&self) -> bool {
        self.color.is_some()
            || self.bold.is_some()
            || self.italic.is_some()
            || self.family.is_some()
            || self.underline
            || self.strike
    }
}

#[derive(Clone, Default)]
struct DivStyle {
    fill: Option<Rgb>,
    border: Option<(Rgb, f64)>,
    border_radius: f64,
    pad_y: Option<f64>,
    pad_x: Option<f64>,
    margin_top: Option<f64>,
    margin_bottom: Option<f64>,
    text: DivTextStyle,
    display: Option<Display>,
    flex_direction: FlexDirection,
    flex_wrap: FlexWrap,
    column_gap: Option<f64>,
    row_gap: Option<f64>,
    justify_content: JustifyContent,
    align_items: AlignItems,
    flex_grow: f64,
    flex_shrink: f64,
    flex_basis: Option<FlexBasis>,
    width: Option<FlexBasis>,
    min_width: Option<f64>,
    string_set: Option<String>,
    direction: Option<Direction>,
    page: Option<Option<String>>,
}

impl DivStyle {
    fn resolved_padding(&self) -> (f64, f64) {
        let default = if self.fill.is_some() || self.border.is_some() {
            6.0
        } else {
            0.0
        };
        (
            self.pad_y.unwrap_or(default).clamp(0.0, 36.0),
            self.pad_x.unwrap_or(default).clamp(0.0, 36.0),
        )
    }

    fn has_box(&self) -> bool {
        let (py, px) = self.resolved_padding();
        self.fill.is_some() || self.border.is_some() || py > 0.0 || px > 0.0
    }
}

#[derive(Clone)]
enum Mod {
    Inserted,
    Deleted,
    Caption,
    Style(DivTextStyle),
}

#[derive(Clone, Copy)]
enum FrameKind {
    Quote,
    Callout {
        accent: Rgb,
        fill: Rgb,
    },
    Code {
        fill: Rgb,
        border: Rgb,
    },
    Box {
        fill: Option<Rgb>,
        border: Option<(Rgb, f64)>,
        pad_y: f64,
        radius: f64,
    },
    /// The fill and the side lines of a Word paragraph.
    Word {
        fill: Option<Rgb>,
        start: Option<Edge>,
        end: Option<Edge>,
    },
}

impl FrameKind {
    fn padding(self) -> f64 {
        match self {
            FrameKind::Quote => 2.0,
            FrameKind::Callout { .. } => 8.0,
            FrameKind::Code { .. } => 6.0,
            FrameKind::Box { pad_y, .. } => pad_y,
            FrameKind::Word { .. } => 0.0,
        }
    }
}

#[derive(Clone, Copy)]
struct Frame {
    kind: FrameKind,
    x: f64,
    w: f64,
    top: f64,
    z: usize,
}

#[derive(Clone)]
enum MarkerKind {
    Text(String),
    Checkbox(Checkbox),
}

enum ListBody<'d> {
    Blocks(&'d [Block]),
    Task {
        rest_str: &'d str,
        rest_inlines: &'d [Inline],
        is_plain: bool,
        tail: &'d [Block],
    },
}

#[derive(Clone, Copy)]
enum MarkerPos {
    /// Right-aligned to `right`, clamped so the marker never draws left of `min_x`.
    RightAligned { right: f64, min_x: f64 },
    /// Left-aligned starting at `x` on its own line, clamped to `max_w`.
    LeftAligned { x: f64, max_w: f64 },
}

struct Marker {
    kind: MarkerKind,
    style: StyleId,
    pos: MarkerPos,
    /// The `/Lbl` structure element of the marker.
    elem: usize,
    dir: Direction,
}

/// A saved position in the page and column flow, for synchronizing sibling
/// columns inside a `.columns` div.
#[derive(Clone, Copy)]
struct FlowPos {
    page: usize,
    col: usize,
    col_dx: f64,
    col_top: f64,
    page_top: f64,
    y: f64,
}

impl FlowPos {
    fn is_after(self, other: Self) -> bool {
        (self.page, self.col) > (other.page, other.col)
            || ((self.page, self.col) == (other.page, other.col) && self.y < other.y)
    }
}

#[derive(Default)]
struct PageBuf {
    /// Background drawing, with a layer number and the column offset.
    /// Deeper frames draw later.
    bg: Vec<(usize, f64, String)>,
    /// The bytes of each background entry before the last one.
    bg_done: usize,
    fg: String,
}

impl PageBuf {
    fn len(&self) -> usize {
        self.fg.len() + self.bg_done + self.bg.last().map_or(0, |(_, _, ops)| ops.len())
    }
}

/// The borders of a Word table cell at the top, the end, the bottom and the
/// start, or `None` for the default grid.
type Edges = Option<[Option<Edge>; 4]>;

/// A table cell before wrapping: column, column span, row span, alignment,
/// header scope, background, borders and text.
struct CellFlow {
    col: usize,
    col_span: usize,
    row_span: usize,
    align: Align,
    /// `None` for a data cell.
    header: Option<HeaderScope>,
    fill: Option<Rgb>,
    edges: Edges,
    /// The [`SourceCell::valign`](super::source::SourceCell::valign) of a
    /// Word cell, else 0.
    valign: f64,
    pieces: Vec<Piece>,
    paras: Vec<table::WordPara>,
}

/// What a table header cell heads.
#[derive(Clone, Copy)]
enum HeaderScope {
    Column,
    Row,
}

/// The cells of a table row that are header cells.
#[derive(Clone, Copy)]
enum RowHeads {
    /// Each cell of a head row heads its column.
    All,
    /// Each cell of a body row that starts in the first `n` columns heads
    /// its row.
    Leading(usize),
}

impl RowHeads {
    /// The scope of the cell that starts in column `col`.
    fn scope(self, col: usize) -> Option<HeaderScope> {
        match self {
            Self::All => Some(HeaderScope::Column),
            Self::Leading(columns) => (col < columns).then_some(HeaderScope::Row),
        }
    }
}

/// A column range occupied by a `rowspan` cell continuing from an earlier row.
#[derive(Clone, Copy)]
struct SpannedGap {
    col: usize,
    col_span: usize,
    /// The rows that the cell spans from this row. The last row has 1 and
    /// draws the bottom border.
    rows_left: usize,
    /// The background of the cell that spans the rows.
    fill: Option<Rgb>,
    /// The borders of the cell that spans the rows.
    edges: Edges,
}

/// A table cell with its wrapped lines.
struct CellLayout {
    col: usize,
    span: usize,
    row_span: usize,
    align: Align,
    fill: Option<Rgb>,
    edges: Edges,
    valign: f64,
    lines: Vec<Line>,
    boxes: Vec<table::LineBox>,
    /// The `/TH` or `/TD` structure element of the cell.
    elem: usize,
}

struct RowLayout {
    cells: Vec<CellLayout>,
    /// Column ranges spanned from earlier rows (need side borders and bottom border on last row).
    spanned_gaps: Vec<SpannedGap>,
}

/// A link: its target and its text.
struct LinkInfo {
    target: LinkTarget,
    text: String,
}

/// Maximum layout passes when resolving `target-counter(attr(href), page)`.
const MAX_TARGET_COUNTER_PASSES: usize = 4;
/// Maximum UTF-8 byte length for evaluated generated text (margin boxes,
/// `string-set`, and link `::before`/`::after` content).
const MAX_GENERATED_TEXT_BYTES: usize = 512;
/// Maximum number of distinct `string-set` names tracked per document.
const MAX_PAGE_STRING_NAMES: usize = 64;
/// Maximum allowed magnitude for `flex-grow` and `flex-shrink`.
const MAX_FLEX_FACTOR: f64 = 1.0e6;

/// Lays out a document and returns its pages.
pub(super) fn render(
    doc: &weavon_ast::Pandoc,
    info: &DocInfo,
    settings: &Settings,
    mut fonts: Fonts,
    context: &mut Context,
) -> Result<Rendered> {
    let max_depth = context.limits.max_nesting_depth.clamp(8, 96);
    let output_limit = usize::try_from(context.limits.max_output_size).unwrap_or(usize::MAX);
    let image_limit = ImageLimit::new(settings.image_mib, context.limits.max_output_size);
    let mut images = ImageStore::new(settings.pdfa, image_limit);

    let needs_multi_pass = settings.sheet.has_target_counters()
        || settings.table_of_contents
        || settings.list_of_figures
        || settings.list_of_tables;
    if !needs_multi_pass {
        let mut layout = Layout::new(
            settings,
            context,
            fonts,
            images,
            max_depth,
            output_limit,
            HashMap::new(),
            0,
            PageNames::default(),
            false,
        );
        layout.run_document(doc, info)?;
        layout.report();
        return layout.finish();
    }

    let mut anchor_pages: HashMap<String, usize> = HashMap::new();
    let mut known_pages: usize = 0;
    let mut known_page_names = PageNames::default();
    let mut pass = 0usize;

    loop {
        let is_final_allowed = pass + 1 >= MAX_TARGET_COUNTER_PASSES;
        let dry_run = pass == 0;
        let mut layout = Layout::new(
            settings,
            context,
            fonts,
            images,
            max_depth,
            output_limit,
            anchor_pages.clone(),
            known_pages,
            known_page_names.clone(),
            dry_run,
        );
        layout.run_document(doc, info)?;

        let new_pages = layout.pages.len();
        let new_anchor_pages: HashMap<String, usize> = layout
            .anchors
            .iter()
            .map(|(id, (page, _, _))| (id.clone(), *page))
            .collect();
        let new_page_names = layout.page_names.clone();
        let converged = !dry_run
            && new_pages == known_pages
            && new_page_names == known_page_names
            && layout
                .used_target_anchors
                .iter()
                .all(|id| anchor_pages.get(id) == new_anchor_pages.get(id));
        if converged || is_final_allowed {
            if !converged {
                layout.pending_diagnostics.push(Diagnostic::warning(
                    "W_PDF_TARGET_COUNTER_UNCONVERGED",
                    cat_u(
                        "CSS target-counter page numbers did not stabilize after ",
                        MAX_TARGET_COUNTER_PASSES as u64,
                        " layout passes; some page references may be approximate.",
                    ),
                ));
            }
            layout.report();
            return layout.finish();
        }
        pass += 1;
        anchor_pages = new_anchor_pages;
        known_pages = new_pages;
        known_page_names = new_page_names;
        fonts = layout.ts.fonts;
        fonts.clear_pass_usage();
        images = layout.images;
    }
}

struct Layout<'d, 'c> {
    s: &'c Settings,
    ctx: &'c mut Context,
    pages: Vec<PageBuf>,
    /// The index of the active page in `pages`.
    page: usize,
    y: f64,
    pending_gap: f64,
    frames: Vec<Frame>,
    /// The number of enclosing frames detached by an active `.columns` or flex row.
    frame_z: usize,
    /// The top padding of detached enclosing frames on newly opened pages.
    outer_frame_pad: f64,
    mods: Vec<Mod>,
    marker: Option<Marker>,
    list_depth: usize,
    anchors: Vec<(String, (usize, f64, f64))>,
    note_anchors: Vec<Option<(usize, f64, f64)>>,
    outlines: Vec<Outline>,
    links: Vec<LinkInfo>,
    /// Each link area: page, rectangle, link and structure element.
    link_areas: Vec<(usize, [f64; 4], usize, Option<usize>)>,
    /// The `/Link` structure element of each link, by link index.
    link_elems: Vec<Option<usize>>,
    notes: Vec<&'d [Block]>,
    /// The note areas at the foot of the pages.
    foot: Footnotes<'d>,
    max_depth: usize,
    /// The combined byte length of every page other than `self.page`.
    content_bytes: usize,
    output_limit: usize,
    /// The first line position of the current page, inside the open frames.
    page_top: f64,
    images: ImageStore,
    tags: Tagger,
    ts: Typeset,
    formulas: Vec<Formula>,
    math_alphabet_fallback: Option<(char, char)>,
    /// The current column and its horizontal offset.
    col: usize,
    col_dx: f64,
    /// The top of the columns on the current page.
    col_top: f64,
    columns_on: bool,
    /// The raw HTML tags that the PDF does not show.
    html_ignored: Vec<String>,
    /// Reference left margin of the page where the current top-level block started.
    x_ref_left: f64,
    /// Reference content-box width of the page where the current top-level block started.
    w_ref: f64,
    /// Active ancestor Div classes and ids for CSS selector matching.
    ancestor_classes: Vec<String>,
    ancestor_ids: Vec<String>,
    /// Named running strings captured by CSS `string-set`, per string name.
    page_strings: Vec<(String, Vec<(usize, String)>)>,
    /// Resolved 0-based page indices for anchors from an earlier pass (`target-counter`).
    anchor_pages: HashMap<String, usize>,
    /// Resolved total page count from an earlier pass (`counter(pages)` in inline content).
    known_page_count: usize,
    /// Anchor IDs queried by `target-counter(attr(href), page)` during this pass.
    used_target_anchors: HashSet<String>,
    /// True on the initial discovery pass of multi-pass `target-counter` layout.
    dry_run: bool,
    /// Non-fatal diagnostics collected during this pass; flushed only on the winning pass.
    pending_diagnostics: Vec<Diagnostic>,
    /// The node of a pending diagnostic, by its index in `pending_diagnostics`.
    pending_nodes: BTreeMap<usize, NodePath>,
    /// Running section number counters for `--number-sections`.
    section_numbers: Vec<i64>,
    /// Minimum heading level seen in the document (for Pandoc-compatible section numbering).
    min_heading_level: i64,
    /// The address of each heading block to its index in document order. A
    /// heading without an id takes its table of contents anchor from this
    /// index, so the contents and the page agree.
    heading_index: HashMap<usize, usize>,
    /// The blocks of the document, for the path of a node.
    blocks: &'d [Block],
    /// The path of each math node, by the address of the node. The first
    /// formula that does not lay out fills it.
    math_paths: Option<HashMap<usize, NodePath>>,
    drawn_para_format: Option<BlockFormat>,
    /// Sequential counter for figures (used to synthesize LOF anchors when `attr.id` is empty).
    figure_counter: usize,
    /// Sequential counter for tables (used to synthesize LOT anchors when `attr.id` is empty).
    table_counter: usize,
    /// True when `title_block` rendered visible content on page 1.
    has_title_on_page_1: bool,
    /// Stack of explicit directions from document metadata, CSS, or enclosing `Div`s.
    dir_stack: Vec<Direction>,
    /// The CSS `page` names that started on each page.
    page_names: PageNames,
    /// The page names from the layout pass before this one, used for the
    /// geometry of pages that this pass has not reached yet.
    known_page_names: PageNames,
    /// The leader of the last emitted link `::after` content, set while
    /// `inline_pieces` turns the following page number into a `Piece::TocPage`.
    pending_leader: Option<LeaderKind>,
}

/// Parses box and text styling from a `Div`'s `style` and direct attributes.
#[cfg(test)]
fn div_style(attr: &Attr) -> DivStyle {
    div_style_with_base(BoxRule::default(), attr, 11.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_task_item_requires_explicit_space_or_end() {
        let followed_by_strong = vec![Block::Plain(vec![
            Inline::Str("\u{2610}".into()),
            Inline::Strong(vec![Inline::Str("bold".into())]),
        ])];
        assert!(split_task_item(&followed_by_strong).is_none());

        let followed_by_space = vec![Block::Plain(vec![
            Inline::Str("\u{2610}".into()),
            Inline::Space,
            Inline::Strong(vec![Inline::Str("bold".into())]),
        ])];
        let (cb, rest_str, rest_inlines, is_plain) =
            split_task_item(&followed_by_space).expect("task with space");
        assert_eq!(cb, Checkbox::Unchecked);
        assert_eq!(rest_str, "");
        assert_eq!(rest_inlines.len(), 1);
        assert!(is_plain);

        let standalone = vec![Block::Plain(vec![Inline::Str("\u{2611}".into())])];
        let (cb, rest_str, rest_inlines, _) =
            split_task_item(&standalone).expect("standalone checkbox task");
        assert_eq!(cb, Checkbox::Checked);
        assert_eq!(rest_str, "");
        assert!(rest_inlines.is_empty());

        let soft_break = vec![Block::Para(vec![
            Inline::Str("\u{2612}".into()),
            Inline::SoftBreak,
            Inline::Str("next".into()),
        ])];
        let (cb, rest_str, rest_inlines, is_plain) =
            split_task_item(&soft_break).expect("task with soft break");
        assert_eq!(cb, Checkbox::Crossed);
        assert_eq!(rest_str, "");
        assert_eq!(rest_inlines.len(), 1);
        assert!(!is_plain);
    }

    #[test]
    fn resolve_column_widths_handles_extreme_weights_without_overflow() {
        let attr_huge = Attr::new(
            "",
            vec!["column".into()],
            vec![("width".into(), "1e308%".into())],
        );
        let attr_small = Attr::new(
            "",
            vec!["column".into()],
            vec![("width".into(), "1%".into())],
        );
        let avail = 454.0;
        let specs = [
            column_width_spec(&attr_huge, avail),
            column_width_spec(&attr_small, avail),
        ];
        let widths = resolve_column_widths(&specs, avail, MIN_COLUMN_WIDTH);
        assert_eq!(widths.len(), 2);
        assert!(
            widths
                .iter()
                .all(|w| w.is_finite() && *w >= MIN_COLUMN_WIDTH - 0.01)
        );
        assert!(
            (widths.iter().sum::<f64>() - avail).abs() < 0.01,
            "{widths:?}"
        );
        assert!((widths[1] - MIN_COLUMN_WIDTH).abs() < 0.01, "{widths:?}");
        assert!(
            (widths[0] - (avail - MIN_COLUMN_WIDTH)).abs() < 0.01,
            "{widths:?}"
        );

        let equal_huge =
            resolve_column_widths(&[Some(1e308), Some(1e308)], avail, MIN_COLUMN_WIDTH);
        assert!((equal_huge[0] - avail / 2.0).abs() < 0.01, "{equal_huge:?}");
        assert!((equal_huge[1] - avail / 2.0).abs() < 0.01, "{equal_huge:?}");
    }

    #[test]
    fn rejects_malformed_padding_and_non_finite_rgb() {
        assert_eq!(css::parse_padding_value("10pt junk"), None);
        assert_eq!(css::parse_padding_value("10pt 20pt junk"), None);
        assert_eq!(css::parse_padding_value("10pt -5pt"), None);
        assert_eq!(css::parse_padding_value("1pt 2pt 3pt 4pt 5pt"), None);
        assert_eq!(css::parse_padding_value("10pt 20pt"), Some((10.0, 20.0)));

        assert_eq!(css::parse_color("rgb(NaN, 0, 0)"), None);
        assert_eq!(css::parse_color("rgb(inf, 0, 0)"), None);
        assert_eq!(css::parse_color("rgb(-inf, 0, 0)"), None);
        assert_eq!(css::parse_color("rgba(NaN%, 50%, 0%, 1)"), None);
        assert_eq!(
            css::parse_color("rgb(255, 0, 128)"),
            Some([1.0, 0.0, 128.0 / 255.0])
        );

        let bad_attr = Attr::new(
            "",
            vec![],
            vec![
                ("padding".into(), "10pt junk".into()),
                ("color".into(), "rgb(NaN, 0, 0)".into()),
                ("background".into(), "rgb(inf, 0, 0)".into()),
                (
                    "style".into(),
                    "padding: 8pt bad; color: rgb(NaN, 10, 20); background-color: rgb(-inf, 0, 0); border-color: rgb(NaN, 0, 0)".into(),
                ),
            ],
        );
        let style = div_style(&bad_attr);
        assert_eq!(style.pad_y, None);
        assert_eq!(style.pad_x, None);
        assert_eq!(style.fill, None);
        assert_eq!(style.text.color, None);
        assert_eq!(style.border, None);
    }

    #[test]
    fn div_border_shorthand_uses_default_stroke_and_overrides_prior_longhands() {
        let solid = div_style(&Attr::new(
            "",
            vec![],
            vec![("style".into(), "border: solid".into())],
        ));
        assert_eq!(solid.border, Some((CODE_BORDER, 0.75)));

        let bool_attr = div_style(&Attr::new(
            "",
            vec![],
            vec![("border".into(), "true".into())],
        ));
        assert_eq!(bool_attr.border, Some((CODE_BORDER, 0.75)));

        let override_zero = div_style(&Attr::new(
            "",
            vec![],
            vec![(
                "style".into(),
                "border-width: 0; border: 1pt solid red".into(),
            )],
        ));
        assert_eq!(override_zero.border, Some(([1.0, 0.0, 0.0], 1.0)));

        let override_color_and_width = div_style(&Attr::new(
            "",
            vec![],
            vec![(
                "style".into(),
                "border-color: blue; border-width: 4pt; border: solid".into(),
            )],
        ));
        assert_eq!(override_color_and_width.border, Some((CODE_BORDER, 0.75)));

        let longhand_after_shorthand = div_style(&Attr::new(
            "",
            vec![],
            vec![(
                "style".into(),
                "border: 1pt solid red; border-width: 2pt; border-color: #0000ff".into(),
            )],
        ));
        assert_eq!(
            longhand_after_shorthand.border,
            Some(([0.0, 0.0, 1.0], 2.0))
        );
    }

    #[test]
    fn checkbox_stroke_caps_proportionally_for_tiny_sizes() {
        for size in [0.5, 1.0, 2.0, 3.0, 5.0, 11.0, 24.0] {
            let side = Checkbox::box_size(size);
            let stroke = checkbox_stroke_width(size, side);
            assert!(stroke.is_finite() && stroke > 0.0);
            assert!(
                stroke <= side * 0.14 + 1e-9,
                "size={size}, side={side}, stroke={stroke}"
            );
        }
        assert!(checkbox_stroke_width(0.5, Checkbox::box_size(0.5)) < 0.1);
        assert!((checkbox_stroke_width(11.0, Checkbox::box_size(11.0)) - 0.88).abs() < 1e-6);
    }

    #[test]
    fn grapheme_clusters_preserve_cyrillic_combining_marks() {
        assert_eq!(grapheme_clusters("а\u{0483}б"), vec!["а\u{0483}", "б"]);
        assert_eq!(
            grapheme_clusters("в\u{0483}\u{0489}г"),
            vec!["в\u{0483}\u{0489}", "г"]
        );
    }

    #[test]
    fn push_char_broken_segs_handles_thousands_of_zero_width_chars_linearly() {
        let mut ctx = weavon_core::Context::pure();
        let fonts = Fonts::load(&mut ctx, &[], None).expect("load bundled fonts");
        let mut ts = Typeset::new(fonts);
        let style = ts
            .intern(&RunStyle {
                cjk: 0,
                size: 11.0,
                bold: false,
                italic: false,
                mono: false,
                family: None,
                caps: false,
                color: TEXT,
                underline: false,
                strike: false,
                bg: None,
                code_box: None,
                scale: 1.0,
                rise: 0.0,
                link: None,
                emphasis: None,
            })
            .expect("intern style");
        let zws: String = std::iter::repeat_n('\u{2060}', 8_000).collect();
        let text = format!("AAAA{zws}BBBBCCCCDDDD");
        let seg = Seg::text(text.clone(), style, &mut ts);
        let mut line = Line::default();
        let mut lines = Vec::new();
        push_char_broken_segs(vec![seg], &mut line, &mut lines, 40.0, &mut ts);
        if !line.segs.is_empty() {
            lines.push(line);
        }
        assert!(lines.len() >= 2, "expected wrapped lines: {}", lines.len());
        let rebuilt: String = lines
            .iter()
            .flat_map(|l| l.segs.iter())
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(rebuilt, text);
    }
}
