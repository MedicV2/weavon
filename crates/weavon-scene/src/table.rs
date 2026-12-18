//! Tables and drawings.

use std::num::NonZeroU32;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::Text;

use crate::SceneError;
use crate::ids::{DrawingId, SectionId};
use crate::para::{Border, Shading};
use crate::units::{ColorRef, Extent, Length, PctThousandths, SignedLength, Width};

/// A table with a normalized grid. The reader resolves `w:gridBefore`,
/// `w:gridAfter` and `w:vMerge` as Word draws them before it calls
/// [`Table::new`].
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    grid: Vec<Length>,
    rows: Vec<Row>,
    cells: Vec<Cell>,
    format: TableFormat,
}

impl Table {
    /// A table. Each cell must be inside the grid, and two cells must not
    /// cover one grid slot. An error is a fault of the reader: that table
    /// gets no scene table, with a warning.
    pub fn new(
        grid: Vec<Length>,
        rows: Vec<Row>,
        cells: Vec<Cell>,
        format: TableFormat,
    ) -> Result<Self, SceneError> {
        let (columns, height) = (grid.len(), rows.len());
        // The `(start, end)` columns of the cells on each row, by start.
        let mut taken: Vec<Vec<(usize, usize)>> = Vec::new();
        taken.resize_with(height, Vec::new);
        for (index, cell) in cells.iter().enumerate() {
            let fault = SceneError::CellOutside { cell: index as u32 };
            let (row, col) = (cell.row as usize, cell.col as usize);
            let row_end = row.checked_add(cell.rows.get() as usize);
            let col_end = col.checked_add(cell.cols.get() as usize);
            let (Some(row_end), Some(col_end)) = (row_end, col_end) else {
                return Err(fault);
            };
            if row_end > height || col_end > columns {
                return Err(fault);
            }
            for spans in taken.at_mut(row..row_end) {
                let at = spans.partition_point(|&(start, _)| start < col_end);
                if at > 0 && spans.at(at - 1).1 > col {
                    return Err(fault);
                }
                spans.insert_at(at, (col, col_end));
            }
        }
        Ok(Self {
            grid,
            rows,
            cells,
            format,
        })
    }

    /// The width of each grid column.
    pub fn grid(&self) -> &[Length] {
        &self.grid
    }

    /// The rows, from the top.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The cells, in row order.
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    /// The table format.
    pub fn format(&self) -> &TableFormat {
        &self.format
    }
}

/// A row of a table.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Row {
    /// The height rule of the row (`w:trHeight`).
    pub height: RowHeight,
    /// A header row that repeats on each page (`w:tblHeader`).
    pub header: bool,
    /// The row does not break across pages (`w:cantSplit`).
    pub cant_split: bool,
    /// The row is hidden.
    pub hidden: bool,
}

/// The height of a row.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RowHeight {
    /// The content decides.
    #[default]
    Auto,
    /// At least a length.
    AtLeast {
        /// The smallest height.
        length: Length,
    },
    /// Exactly a length.
    Exact {
        /// The height.
        length: Length,
    },
}

/// A cell of a table, at its start slot of the grid.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    /// The start row.
    pub row: u32,
    /// The start grid column.
    pub col: u32,
    /// The number of rows.
    pub rows: NonZeroU32,
    /// The number of grid columns.
    pub cols: NonZeroU32,
    /// The format of the cell (`w:tcPr`).
    pub format: CellFormat,
}

impl Cell {
    /// A cell of one slot.
    pub fn new(row: u32, col: u32) -> Self {
        Self {
            row,
            col,
            rows: NonZeroU32::MIN,
            cols: NonZeroU32::MIN,
            format: CellFormat::default(),
        }
    }
}

/// The format of a table.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableFormat {
    /// The preferred width.
    pub width: Width,
    /// The indent from the margin.
    pub indent: SignedLength,
    /// The borders of the table (`w:tblBorders`).
    pub borders: TableBorders,
    /// The default cell margins.
    pub cell_margins: Insets,
    /// The table style name, for example `TableGrid`.
    pub style: Option<Text>,
}

/// The borders of a table or a cell.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TableBorders {
    /// The border above the table or the cell.
    pub top: Option<Border>,
    /// The border below the table or the cell.
    pub bottom: Option<Border>,
    /// The border at the start.
    pub start: Option<Border>,
    /// The border at the end.
    pub end: Option<Border>,
    /// The inner horizontal borders.
    pub inside_h: Option<Border>,
    /// The inner vertical borders.
    pub inside_v: Option<Border>,
}

/// The format of a cell.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CellFormat {
    /// The preferred width.
    pub width: Width,
    /// The borders of the cell (`w:tcBorders`).
    pub borders: TableBorders,
    /// The background of the cell (`w:shd`).
    pub shading: Option<Shading>,
    /// The vertical alignment of the content.
    pub vertical_align: CellAlign,
    /// The margins, when they differ from the table margins.
    pub margins: Option<Insets>,
}

/// The vertical alignment of a cell.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CellAlign {
    /// At the top.
    #[default]
    Top,
    /// In the centre.
    Center,
    /// At the bottom.
    Bottom,
}

/// The inner margins of a box.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Insets {
    /// The top margin.
    pub top: Length,
    /// The bottom margin.
    pub bottom: Length,
    /// The margin at the start.
    pub start: Length,
    /// The margin at the end.
    pub end: Length,
}

/// A picture, a text box, a shape or a group.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct Drawing {
    /// Where the drawing goes.
    pub placement: DrawingPlacement,
    /// The size.
    pub extent: Extent,
    /// The rotation around the centre.
    pub rotation: Rotation,
    /// The horizontal and vertical flips.
    pub flip: Flip,
    /// The picture, the text box, the shape or the group.
    pub content: DrawingContent,
}

impl Drawing {
    /// A drawing with no rotation and no flip.
    pub fn new(placement: DrawingPlacement, extent: Extent, content: DrawingContent) -> Self {
        Self {
            placement,
            extent,
            rotation: Rotation::default(),
            flip: Flip::default(),
            content,
        }
    }
}

/// Where a drawing goes.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum DrawingPlacement {
    /// `wp:inline` (ECMA-376 20.4.2.8): on the text line, at its
    /// [`crate::RunKind::Drawing`] run.
    Inline,
    /// `wp:anchor` (20.4.2.3).
    Floating {
        /// The position and the wrap.
        floating: Floating,
    },
    /// A child of a group drawing.
    InGroup {
        /// The group drawing that holds this drawing.
        group: DrawingId,
        /// The offset in the group.
        offset: Extent,
    },
}

/// The position and the wrap of a floating drawing.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Floating {
    /// What the drawing is anchored to.
    pub anchor: FloatAnchor,
    /// The horizontal and vertical position.
    pub position: Position,
    /// The text wrap.
    pub wrap: Wrap,
    /// The paint order.
    pub z: ZOrder,
    /// The drawing can overlap other drawings.
    pub allow_overlap: bool,
    /// The position is relative to the table cell that holds the anchor.
    pub in_cell: bool,
}

/// What a floating drawing is anchored to.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FloatAnchor {
    /// The run that holds it.
    #[default]
    Run,
    /// A section, for a drawing of a header or a slide.
    Section {
        /// The section that the drawing belongs to.
        section: SectionId,
    },
}

/// The position of a floating drawing.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Position {
    /// The horizontal position.
    pub h: HPos,
    /// The vertical position.
    pub v: VPos,
}

/// A horizontal position.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HPos {
    /// An offset from a reference.
    Offset {
        /// The reference.
        from: HRef,
        /// The offset.
        by: SignedLength,
    },
    /// An alignment on a reference.
    Align {
        /// The reference.
        from: HRef,
        /// The alignment.
        align: HAlign,
    },
    /// A part of the width of a reference.
    Pct {
        /// The reference.
        from: HRef,
        /// The part.
        pct: PctThousandths,
    },
}

impl Default for HPos {
    fn default() -> Self {
        Self::Offset {
            from: HRef::Column,
            by: SignedLength::ZERO,
        }
    }
}

/// A vertical position.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VPos {
    /// An offset from a reference.
    Offset {
        /// The reference.
        from: VRef,
        /// The offset.
        by: SignedLength,
    },
    /// An alignment on a reference.
    Align {
        /// The reference.
        from: VRef,
        /// The alignment.
        align: VAlign,
    },
    /// A part of the height of a reference.
    Pct {
        /// The reference.
        from: VRef,
        /// The part.
        pct: PctThousandths,
    },
}

impl Default for VPos {
    fn default() -> Self {
        Self::Offset {
            from: VRef::Paragraph,
            by: SignedLength::ZERO,
        }
    }
}

/// A horizontal reference (`ST_RelFromH`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HRef {
    /// The text column.
    #[default]
    Column,
    /// The edge of the page (`page`).
    Page,
    /// The page margins (`margin`).
    Margin,
    /// The character of the anchor (`character`).
    Character,
    /// The left margin (`leftMargin`).
    LeftMargin,
    /// The right margin (`rightMargin`).
    RightMargin,
    /// The inside margin (`insideMargin`).
    InsideMargin,
    /// The outside margin (`outsideMargin`).
    OutsideMargin,
}

/// A vertical reference (`ST_RelFromV`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VRef {
    /// The paragraph of the anchor (`paragraph`).
    #[default]
    Paragraph,
    /// The edge of the page (`page`).
    Page,
    /// The page margins (`margin`).
    Margin,
    /// The line of the anchor (`line`).
    Line,
    /// The top margin (`topMargin`).
    TopMargin,
    /// The bottom margin (`bottomMargin`).
    BottomMargin,
    /// The inside margin (`insideMargin`).
    InsideMargin,
    /// The outside margin (`outsideMargin`).
    OutsideMargin,
}

/// A horizontal alignment.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HAlign {
    /// At the left edge of the reference (`left`).
    #[default]
    Left,
    /// Centre.
    Center,
    /// At the right edge of the reference (`right`).
    Right,
    /// At the inside edge of the reference (`inside`).
    Inside,
    /// At the outside edge of the reference (`outside`).
    Outside,
}

/// A vertical alignment.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VAlign {
    /// At the top edge of the reference (`top`).
    #[default]
    Top,
    /// Centre.
    Center,
    /// At the bottom edge of the reference (`bottom`).
    Bottom,
    /// At the inside edge of the reference (`inside`).
    Inside,
    /// At the outside edge of the reference (`outside`).
    Outside,
}

/// The text wrap of a floating drawing.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Wrap {
    /// The text goes around the box.
    #[default]
    Square,
    /// The text goes around the outline.
    Tight,
    /// The text goes through the open parts of the outline.
    Through,
    /// The text is above and below only.
    TopAndBottom,
    /// No wrap. The drawing is in front of the text or behind it.
    None {
        /// Behind the text.
        behind: bool,
    },
}

/// The paint order of a floating drawing (`wp:anchor/@relativeHeight`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ZOrder {
    /// The relative height. A higher value paints later.
    pub relative_height: u32,
}

/// The rotation of a drawing, in 60,000ths of a degree.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rotation {
    /// The clockwise angle (`rot`).
    pub angle: i32,
}

/// The flips of a drawing.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Flip {
    /// Flipped left to right.
    pub horizontal: bool,
    /// Flipped top to bottom.
    pub vertical: bool,
}

/// The content of a drawing.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum DrawingContent {
    /// A picture (`pic:pic`).
    Picture {
        /// The path of the media file, as the tree `Image` shows it.
        src: Text,
    },
    /// A text box. The content is the story of the drawing.
    TextBox {
        /// The format of the box.
        format: TextBoxFormat,
    },
    /// A shape with no text.
    Shape {
        /// The format of the shape.
        format: ShapeFormat,
    },
    /// A group. Its children have [`DrawingPlacement::InGroup`].
    Group,
}

/// The format of a text box.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextBoxFormat {
    /// The inner margins.
    pub insets: Insets,
    /// The background of the box, or `None` for no fill.
    pub fill: Option<Fill>,
    /// The outline.
    pub line: Option<Line>,
    /// The text runs from top to bottom.
    pub vertical: bool,
}

/// The format of a shape.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShapeFormat {
    /// The preset geometry, for example `rect`.
    pub geometry: Text,
    /// The inside colour of the shape, or `None` for no fill.
    pub fill: Option<Fill>,
    /// The outline.
    pub line: Option<Line>,
}

/// A fill of one colour.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fill {
    /// The colour.
    pub color: ColorRef,
}

/// An outline.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Line {
    /// The thickness of the outline.
    pub width: Length,
    /// The colour.
    pub color: ColorRef,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_refuses_a_cell_outside_the_grid_or_over_another_cell() {
        let grid = vec![Length::twips(100); 2];
        let rows = vec![Row::default(); 2];
        let ok = Table::new(
            grid.clone(),
            rows.clone(),
            vec![Cell::new(0, 0), Cell::new(0, 1), Cell::new(1, 0)],
            TableFormat::default(),
        );
        assert!(ok.is_ok());
        let outside = Table::new(
            grid.clone(),
            rows.clone(),
            vec![Cell::new(2, 0)],
            TableFormat::default(),
        );
        assert_eq!(outside, Err(SceneError::CellOutside { cell: 0 }));
        let mut wide = Cell::new(0, 0);
        wide.cols = NonZeroU32::new(2).unwrap_or(NonZeroU32::MIN);
        let overlap = Table::new(
            grid,
            rows,
            vec![wide, Cell::new(0, 1)],
            TableFormat::default(),
        );
        assert_eq!(overlap, Err(SceneError::CellOutside { cell: 1 }));
    }
}
