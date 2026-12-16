use std::num::NonZeroU32;
use std::ops::Range;

use crate::boxes::PageBoxes;
use crate::geometry::{Point, Rect, Transform2D};

/// The number of a page, from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PageNumber(NonZeroU32);

impl PageNumber {
    /// Page 1.
    pub const FIRST: Self = Self(NonZeroU32::MIN);

    /// The page with this number, or `None` for 0.
    pub const fn new(number: u32) -> Option<Self> {
        match NonZeroU32::new(number) {
            Some(number) => Some(Self(number)),
            None => None,
        }
    }

    /// The number.
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

/// A paint colour with 8 bits for each component.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Color {
    /// No paint.
    Transparent,
    /// A grey level from 0 (black) to 255 (white).
    Gray {
        /// The level.
        level: u8,
    },
    /// An sRGB colour with an alpha value.
    Rgba {
        /// Red.
        r: u8,
        /// Green.
        g: u8,
        /// Blue.
        b: u8,
        /// Alpha, from 0 (no paint) to 255 (opaque).
        a: u8,
    },
    /// A process colour.
    Cmyk {
        /// Cyan.
        c: u8,
        /// Magenta.
        m: u8,
        /// Yellow.
        y: u8,
        /// Black.
        k: u8,
    },
}

impl Color {
    /// Black.
    pub const BLACK: Self = Self::Gray { level: 0 };

    /// Whether the colour paints nothing.
    pub fn is_transparent(self) -> bool {
        matches!(self, Self::Transparent | Self::Rgba { a: 0, .. })
    }
}

/// How text is painted, as the PDF operator `Tr` sets it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TextRenderMode {
    /// Fill the glyphs (`Tr` 0).
    #[default]
    Fill = 0,
    /// Stroke the outlines (`Tr` 1).
    Stroke = 1,
    /// Fill, then stroke (`Tr` 2).
    FillStroke = 2,
    /// Paint nothing (`Tr` 3).
    Invisible = 3,
    /// Fill, then add to the clip path (`Tr` 4).
    FillClip = 4,
    /// Stroke, then add to the clip path (`Tr` 5).
    StrokeClip = 5,
    /// Fill, stroke, then add to the clip path (`Tr` 6).
    FillStrokeClip = 6,
    /// Only add to the clip path, and paint nothing (`Tr` 7).
    Clip = 7,
}

impl TextRenderMode {
    /// The mode of a `Tr` value from 0 to 7.
    pub fn from_pdf(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Fill,
            1 => Self::Stroke,
            2 => Self::FillStroke,
            3 => Self::Invisible,
            4 => Self::FillClip,
            5 => Self::StrokeClip,
            6 => Self::FillStrokeClip,
            7 => Self::Clip,
            _ => return None,
        })
    }

    /// The `Tr` value.
    pub fn to_pdf(self) -> u8 {
        self as u8
    }

    /// Whether the mode paints the glyphs.
    pub fn is_painted(self) -> bool {
        !matches!(self, Self::Invisible | Self::Clip)
    }
}

/// The direction in which the glyphs of a run advance.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WritingDirection {
    /// Left to right in horizontal lines.
    #[default]
    HorizontalLtr,
    /// Right to left in horizontal lines.
    HorizontalRtl,
    /// Top to bottom in vertical lines that go from right to left.
    VerticalRl,
    /// Top to bottom in vertical lines that go from left to right.
    VerticalLr,
}

/// One glyph of a [`GlyphRun`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    /// The glyph id in the font of the run.
    pub glyph_id: u32,
    /// The bytes of [`GlyphRun::text`] that the glyph shows. A ligature
    /// shows several characters, and a glyph with no text has an empty
    /// range.
    pub text_range: Range<u32>,
    /// The origin in display space. Horizontal text has its origin on the
    /// baseline. Vertical text has its origin at the top of the glyph, by
    /// default at the middle of the glyph width.
    pub origin: Point,
    /// The advance to the origin of the next glyph, in points.
    pub advance: f32,
    /// The box of the glyph, in display space.
    pub bbox: Rect,
}

impl Glyph {
    /// A glyph.
    pub fn new(
        glyph_id: u32,
        text_range: Range<u32>,
        origin: Point,
        advance: f32,
        bbox: Rect,
    ) -> Self {
        Self {
            glyph_id,
            text_range,
            origin,
            advance,
            bbox,
        }
    }
}

/// Glyphs of one font, size and paint, in display space.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphRun {
    /// The name or the key of the font.
    pub font: String,
    /// The font size in points.
    pub font_size: f32,
    /// The direction in which the glyphs advance.
    pub direction: WritingDirection,
    /// The fill colour, or the stroke colour of a stroke mode.
    pub color: Color,
    /// The constant opacity, from 0 to 1.
    pub opacity: f32,
    /// How the glyphs are painted.
    pub render_mode: TextRenderMode,
    /// The Unicode text of the run.
    pub text: String,
    /// The glyphs, in the order of the content.
    pub glyphs: Vec<Glyph>,
    /// The box of all glyphs.
    pub bbox: Rect,
    /// The text matrix, from text space to display space. It holds the
    /// rotation, skew and scale of the text. Glyph origins and boxes already
    /// include it.
    pub transform: Transform2D,
    /// The marked-content identifier (MCID) of a tagged PDF.
    pub mcid: Option<u32>,
    /// The tag of the node of a typesetter.
    pub node_id: Option<u64>,
    /// Whether the clip path hides the whole run.
    pub clipped_out: bool,
}

impl GlyphRun {
    /// A run of opaque black filled text with no glyphs, no transform and no
    /// tags.
    pub fn new(
        font: impl Into<String>,
        font_size: f32,
        text: impl Into<String>,
        bbox: Rect,
    ) -> Self {
        Self {
            font: font.into(),
            font_size,
            direction: WritingDirection::HorizontalLtr,
            color: Color::BLACK,
            opacity: 1.0,
            render_mode: TextRenderMode::Fill,
            text: text.into(),
            glyphs: Vec::new(),
            bbox,
            transform: Transform2D::IDENTITY,
            mcid: None,
            node_id: None,
            clipped_out: false,
        }
    }

    /// Whether a reader of the page cannot see the run. That is so when its
    /// mode paints nothing, its paint is transparent, its opacity is not
    /// more than 0 or is NaN, or the clip path hides it.
    pub fn is_invisible(&self) -> bool {
        !self.render_mode.is_painted() || !paints(self.color, self.opacity) || self.clipped_out
    }
}

fn paints(color: Color, opacity: f32) -> bool {
    !color.is_transparent() && opacity > 0.0
}

/// One segment operator of a [`VectorPath`], in display space.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathOp {
    /// Start a new subpath.
    MoveTo {
        /// The start point.
        to: Point,
    },
    /// A straight line.
    LineTo {
        /// The end point.
        to: Point,
    },
    /// A cubic Bézier curve.
    CubicTo {
        /// The first control point.
        c1: Point,
        /// The second control point.
        c2: Point,
        /// The end point.
        to: Point,
    },
    /// A line back to the start of the subpath.
    Close,
}

/// The rule that decides which points are inside a path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FillRule {
    /// The nonzero winding number rule.
    #[default]
    NonZero,
    /// The even-odd rule.
    EvenOdd,
}

/// The fill of a path.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fill {
    /// The colour.
    pub color: Color,
    /// The constant opacity, from 0 to 1.
    pub opacity: f32,
    /// The rule that decides the inside.
    pub rule: FillRule,
}

impl Fill {
    /// An opaque fill with the nonzero rule.
    pub fn new(color: Color) -> Self {
        Self {
            color,
            opacity: 1.0,
            rule: FillRule::NonZero,
        }
    }
}

/// The stroke of a path.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    /// The colour.
    pub color: Color,
    /// The constant opacity, from 0 to 1.
    pub opacity: f32,
    /// The line width in points.
    pub width: f32,
    /// The lengths of the dashes and the gaps. Empty for a solid line.
    pub dash: Vec<f32>,
    /// The distance into the dash pattern at the start of the line.
    pub dash_phase: f32,
}

impl Stroke {
    /// An opaque solid stroke.
    pub fn new(color: Color, width: f32) -> Self {
        Self {
            color,
            opacity: 1.0,
            width,
            dash: Vec::new(),
            dash_phase: 0.0,
        }
    }
}

/// A painted path in display space.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct VectorPath {
    /// The segments.
    pub ops: Vec<PathOp>,
    /// The fill, if the path is filled.
    pub fill: Option<Fill>,
    /// The stroke, if the path is stroked.
    pub stroke: Option<Stroke>,
    /// The box of the segments.
    pub bbox: Rect,
    /// The marked-content identifier (MCID) of a tagged PDF.
    pub mcid: Option<u32>,
    /// The tag of the node of a typesetter.
    pub node_id: Option<u64>,
}

impl VectorPath {
    /// A path with no fill, no stroke and no tags.
    pub fn new(ops: Vec<PathOp>, bbox: Rect) -> Self {
        Self {
            ops,
            fill: None,
            stroke: None,
            bbox,
            mcid: None,
            node_id: None,
        }
    }
}

/// A raster image on the page.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct PageImage {
    /// The key of the image data, for example the name of a PDF image
    /// object or a path in the media bag.
    pub key: String,
    /// The width in pixels.
    pub width: u32,
    /// The height in pixels.
    pub height: u32,
    /// The box of the image, in display space.
    pub bbox: Rect,
    /// The transform from the unit square of the image to display space.
    pub transform: Transform2D,
    /// The marked-content identifier (MCID) of a tagged PDF.
    pub mcid: Option<u32>,
    /// The tag of the node of a typesetter.
    pub node_id: Option<u64>,
}

impl PageImage {
    /// An image with no tags.
    pub fn new(
        key: impl Into<String>,
        width: u32,
        height: u32,
        bbox: Rect,
        transform: Transform2D,
    ) -> Self {
        Self {
            key: key.into(),
            width,
            height,
            bbox,
            transform,
            mcid: None,
            node_id: None,
        }
    }
}

/// One positioned item, in the paint order of the page.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum PageItem {
    /// Text.
    GlyphRun(GlyphRun),
    /// A painted path.
    Path(VectorPath),
    /// A raster image.
    Image(PageImage),
}

impl PageItem {
    /// The box of the item, in display space.
    pub fn bbox(&self) -> Rect {
        match self {
            Self::GlyphRun(run) => run.bbox,
            Self::Path(path) => path.bbox,
            Self::Image(image) => image.bbox,
        }
    }

    /// The tag of the node of a typesetter.
    pub fn node_id(&self) -> Option<u64> {
        match self {
            Self::GlyphRun(run) => run.node_id,
            Self::Path(path) => path.node_id,
            Self::Image(image) => image.node_id,
        }
    }

    fn is_ink(&self) -> bool {
        match self {
            Self::GlyphRun(run) => !run.is_invisible(),
            Self::Path(path) => {
                path.fill
                    .is_some_and(|fill| paints(fill.color, fill.opacity))
                    || path
                        .stroke
                        .as_ref()
                        .is_some_and(|stroke| paints(stroke.color, stroke.opacity))
            }
            Self::Image(_) => true,
        }
    }
}

/// The kind of an [`Annotation`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AnnotationKind {
    /// A link to a URI or a place in the document.
    Link,
    /// A form field.
    Widget,
    /// A note.
    TextNote,
    /// A highlight mark.
    Highlight,
    /// A region marked for redaction.
    Redaction,
    /// A kind with no variant of its own.
    Other {
        /// The PDF `/Subtype` name, or the name that the source gives.
        subtype: String,
    },
}

/// An object above the content of the page, for example a link or a form
/// field.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    /// The kind.
    pub kind: AnnotationKind,
    /// The box, in display space.
    pub bbox: Rect,
    /// The text of the annotation (`/Contents`).
    pub contents: Option<String>,
    /// The target URI of a link.
    pub uri: Option<String>,
    /// The target page of a link.
    pub dest_page: Option<PageNumber>,
    /// The name of a form field.
    pub field_name: Option<String>,
    /// The value of a form field.
    pub field_value: Option<String>,
    /// Whether a viewer hides the annotation.
    pub hidden: bool,
    /// Whether a printer prints the annotation.
    pub printable: bool,
}

impl Annotation {
    /// An annotation with no text and no target. It has the PDF default
    /// flags, so a viewer shows it and a printer does not print it.
    pub fn new(kind: AnnotationKind, bbox: Rect) -> Self {
        Self {
            kind,
            bbox,
            contents: None,
            uri: None,
            dest_page: None,
            field_name: None,
            field_value: None,
            hidden: false,
            printable: false,
        }
    }
}

/// A marked-content sequence of the page content (ISO 32000-1, 14.6).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct MarkedContentSpan {
    /// The tag, for example `P` or `Span`.
    pub tag: String,
    /// The marked-content identifier (MCID).
    pub mcid: Option<u32>,
    /// The replacement text (`/ActualText`).
    pub actual_text: Option<String>,
    /// The alternate description (`/Alt`).
    pub alt: Option<String>,
    /// The language (`/Lang`).
    pub lang: Option<String>,
    /// The indexes of the items in [`Page::items`] that the sequence holds.
    pub item_range: Range<u32>,
}

impl MarkedContentSpan {
    /// A sequence with no MCID and no properties.
    pub fn new(tag: impl Into<String>, item_range: Range<u32>) -> Self {
        Self {
            tag: tag.into(),
            mcid: None,
            actual_text: None,
            alt: None,
            lang: None,
            item_range,
        }
    }
}

/// A child of a [`StructNode`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StructChild {
    /// The node at this index of [`Page::structure`].
    Node(u32),
    /// The marked content with this MCID on this page.
    Content {
        /// The page of the content.
        page: PageNumber,
        /// The marked-content identifier.
        mcid: u32,
    },
}

/// A structure element of a tagged PDF, or a structure node of a
/// typesetter.
///
/// ADR 0005, rule 6, puts the structure tree of a tagged PDF into P3. Each
/// page holds the nodes that have content on it, so the pages stay
/// independent. A node with content on more than one page is on each of
/// these pages, with the same [`StructNode::node_id`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct StructNode {
    /// The structure type, for example `H1`, `P` or `Figure`.
    pub role: String,
    /// The identity of the node across pages.
    pub node_id: Option<u64>,
    /// The alternate description (`/Alt`).
    pub alt: Option<String>,
    /// The replacement text (`/ActualText`).
    pub actual_text: Option<String>,
    /// The language (`/Lang`).
    pub lang: Option<String>,
    /// The children, in reading order.
    pub children: Vec<StructChild>,
}

impl StructNode {
    /// A node with no properties and no children.
    pub fn new(role: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            node_id: None,
            alt: None,
            actual_text: None,
            lang: None,
            children: Vec::new(),
        }
    }
}

/// One positioned page.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    /// The page number.
    pub number: PageNumber,
    /// The boundaries and the rotation.
    pub boxes: PageBoxes,
    /// The items, in paint order.
    pub items: Vec<PageItem>,
    /// The annotations.
    pub annotations: Vec<Annotation>,
    /// The marked-content sequences.
    pub marked_content: Vec<MarkedContentSpan>,
    /// The structure nodes that have content on this page.
    pub structure: Vec<StructNode>,
}

impl Page {
    /// An empty page.
    pub fn new(number: PageNumber, boxes: PageBoxes) -> Self {
        Self {
            number,
            boxes,
            items: Vec::new(),
            annotations: Vec::new(),
            marked_content: Vec::new(),
            structure: Vec::new(),
        }
    }

    /// The counts and the font sizes of the page.
    pub fn summary(&self) -> PageSummary {
        let mut summary = PageSummary {
            page_number: self.number,
            display_size: self.boxes.display_size(),
            glyph_count: 0,
            run_count: 0,
            path_count: 0,
            image_count: 0,
            annotation_count: count(self.annotations.len()),
            invisible_run_count: 0,
            ink_bbox: ink_bbox(&self.items),
            font_sizes: Vec::new(),
        };
        let mut sizes = std::collections::BTreeMap::<u16, u32>::new();
        for item in &self.items {
            match item {
                PageItem::GlyphRun(run) => {
                    let glyphs = count(run.glyphs.len());
                    summary.run_count = summary.run_count.saturating_add(1);
                    summary.glyph_count = summary.glyph_count.saturating_add(glyphs);
                    summary.invisible_run_count = summary
                        .invisible_run_count
                        .saturating_add(u32::from(run.is_invisible()));
                    if let Some(size) = tenth_points(run.font_size).filter(|_| glyphs > 0) {
                        let size = sizes.entry(size).or_default();
                        *size = size.saturating_add(glyphs);
                    }
                }
                PageItem::Path(_) => summary.path_count = summary.path_count.saturating_add(1),
                PageItem::Image(_) => summary.image_count = summary.image_count.saturating_add(1),
            }
        }
        summary.font_sizes = sizes.into_iter().collect();
        summary
    }

    /// An estimate of the memory that the page holds, in bytes.
    pub fn estimated_bytes(&self) -> usize {
        size_of::<Self>()
            + vec_bytes(&self.items, item_bytes)
            + vec_bytes(&self.annotations, |annotation| {
                text_bytes(&annotation.contents)
                    + text_bytes(&annotation.uri)
                    + text_bytes(&annotation.field_name)
                    + text_bytes(&annotation.field_value)
                    + match &annotation.kind {
                        AnnotationKind::Other { subtype } => subtype.capacity(),
                        _ => 0,
                    }
            })
            + vec_bytes(&self.marked_content, |span| {
                span.tag.capacity()
                    + text_bytes(&span.actual_text)
                    + text_bytes(&span.alt)
                    + text_bytes(&span.lang)
            })
            + vec_bytes(&self.structure, |node| {
                node.role.capacity()
                    + text_bytes(&node.alt)
                    + text_bytes(&node.actual_text)
                    + text_bytes(&node.lang)
                    + vec_bytes(&node.children, |_| 0)
            })
    }
}

fn ink_bbox(items: &[PageItem]) -> Option<Rect> {
    let mut boxes = items
        .iter()
        .filter(|item| item.is_ink())
        .map(PageItem::bbox);
    let first = boxes.next()?;
    boxes.try_fold(first, Rect::union)
}

fn item_bytes(item: &PageItem) -> usize {
    match item {
        PageItem::GlyphRun(run) => {
            run.font.capacity() + run.text.capacity() + vec_bytes(&run.glyphs, |_| 0)
        }
        PageItem::Path(path) => {
            vec_bytes(&path.ops, |_| 0)
                + path
                    .stroke
                    .as_ref()
                    .map_or(0, |stroke| vec_bytes(&stroke.dash, |_| 0))
        }
        PageItem::Image(image) => image.key.capacity(),
    }
}

fn vec_bytes<T>(values: &Vec<T>, heap: impl Fn(&T) -> usize) -> usize {
    values.capacity() * size_of::<T>() + values.iter().map(heap).sum::<usize>()
}

fn text_bytes(text: &Option<String>) -> usize {
    text.as_ref().map_or(0, String::capacity)
}

fn count(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}

fn tenth_points(size: f32) -> Option<u16> {
    let tenths = (size.abs() * 10.0).round();
    (1.0..=f32::from(u16::MAX))
        .contains(&tenths)
        .then_some(tenths as u16)
}

/// The counts and the font sizes of one page. A [`crate::PageArena`] keeps
/// the summary of each page in memory.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct PageSummary {
    /// The page number.
    pub page_number: PageNumber,
    /// The width and the height of the shown page.
    pub display_size: (f32, f32),
    /// The number of glyphs in all runs.
    pub glyph_count: u32,
    /// The number of glyph runs.
    pub run_count: u32,
    /// The number of paths.
    pub path_count: u32,
    /// The number of images.
    pub image_count: u32,
    /// The number of annotations.
    pub annotation_count: u32,
    /// The number of runs for which [`GlyphRun::is_invisible`] is true.
    pub invisible_run_count: u32,
    /// The box of all items that put paint on the page. It is `None` when
    /// no item puts paint on the page, or when the width or the height of
    /// the box does not fit in an `f32`.
    pub ink_bbox: Option<Rect>,
    /// Each font size in tenths of a point, in ascending order, with the
    /// number of glyphs of that size. It counts each run with glyphs,
    /// visible or not, whose size rounds to 0.1 to 6553.5 points. A
    /// negative size counts as its magnitude.
    pub font_sizes: Vec<(u16, u32)>,
}
