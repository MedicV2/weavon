//! The scene of a source document and its key mirror.

use std::collections::HashMap;
use std::ops::Range;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::Text;

use crate::NonEmpty;
use crate::ids::{
    BlockKey, CommentId, DrawingId, FontId, ListDefId, ListId, NodeIx, NoteId, ParaFormatId,
    ParaId, RevisionId, RunFormatId, SectionId, StoryId, StyleId, TableId,
};
use crate::page::{DocDefaults, DocSettings, Section};
use crate::para::{FontFace, ParaFormat, Paragraph, RunFormat};
use crate::style::{Comment, ListDef, ListInstance, NamedStyle, Note, Revision, Role};
use crate::table::{Drawing, Table};
use crate::tokens::{LeafTokens, RunToken};
use crate::tree::{NodeKind, PandocCell, Slot};

/// The format family of the source.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    /// A Word document.
    Docx,
    /// A presentation.
    Pptx,
    /// A workbook.
    Xlsx,
}

/// A story: a list of paragraphs and tables that flow together.
#[derive(Debug, Clone, PartialEq)]
pub struct Story {
    pub(crate) kind: StoryKind,
    pub(crate) items: Vec<Content>,
}

impl Story {
    /// The kind of story.
    pub fn kind(&self) -> StoryKind {
        self.kind
    }

    /// The paragraphs and tables, in order.
    pub fn items(&self) -> &[Content] {
        &self.items
    }
}

/// The kind of a story.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StoryKind {
    /// The main text.
    Body,
    /// A page header (`w:hdr`).
    Header,
    /// A page footer (`w:ftr`).
    Footer,
    /// The content of a text box.
    TextBox {
        /// The drawing that holds the text box.
        drawing: DrawingId,
    },
    /// The content of a table cell.
    Cell {
        /// The table that holds the cell.
        table: TableId,
        /// The index in [`Table::cells`].
        cell: u32,
    },
    /// The content of a note.
    Note {
        /// The note that holds the content.
        note: NoteId,
    },
    /// The content of a comment.
    Comment {
        /// The comment that holds the content.
        comment: CommentId,
    },
}

/// An item of a story.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Content {
    /// A paragraph.
    Para {
        /// The paragraph.
        para: ParaId,
    },
    /// A table of the story.
    Table {
        /// The table at this item.
        table: TableId,
    },
}

/// The place of a paragraph.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParaPlace {
    /// The story that holds the paragraph.
    pub story: StoryId,
    /// The index in the items of the story.
    pub index: u32,
    /// The section: the section of the body item that holds the paragraph,
    /// directly or through a table, a text box anchor or a cell. `None` for
    /// a header, a footer, a note and a comment.
    pub section: Option<SectionId>,
}

/// The source of a node of the tree.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attach {
    /// Pieces of paragraphs: for a `Para`, `Plain`, `Header`, `CodeBlock`,
    /// `LineBlock`, `RawBlock`, a definition term, a border
    /// `HorizontalRule`, or a meta value.
    Paras {
        /// The pieces, in order.
        pieces: NonEmpty<ParaPiece>,
    },
    /// A source table, for a `Table` node.
    Table {
        /// The source table of the node.
        table: TableId,
    },
    /// A drawing: a `HorizontalRule` or a `Para` from a shape fallback.
    Drawing {
        /// The source drawing of the node.
        drawing: DrawingId,
    },
}

/// A range of the runs of a paragraph.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParaPiece {
    /// The paragraph.
    pub para: ParaId,
    /// The indexes of the runs in `Paragraph::runs`.
    pub runs: Range<u32>,
}

impl ParaPiece {
    /// A piece.
    pub fn new(para: ParaId, runs: Range<u32>) -> Self {
        Self { para, runs }
    }
}

/// A node of the key mirror: a block, a term or a meta value of the reader
/// document, in preorder.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceNode {
    /// The key of the subtree.
    pub key: BlockKey,
    /// The kind of source format that fits the node.
    pub role: Role,
    /// A block, a term or a meta value.
    pub kind: NodeKind,
    /// The parent node in the mirror, or `None` for a root.
    pub parent: Option<NodeIx>,
    /// The slot of the parent that holds the node.
    pub slot: Slot,
    /// The index in the slot.
    pub index: u32,
    /// The node after the subtree.
    pub end: NodeIx,
    /// The source.
    pub attach: Option<Attach>,
    /// The style of the `custom-style` attribute, when the source has it.
    pub custom_style: Option<StyleId>,
    /// A `Div` with no `custom-style`: its children take its place.
    pub transparent: bool,
}

/// The tokens of a source leaf, the tokens of its runs, and the run token of
/// each leaf token that matched one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeafSource {
    pub(crate) tokens: LeafTokens,
    pub(crate) runs: Vec<RunToken>,
    pub(crate) map: Vec<Option<u32>>,
}

impl LeafSource {
    /// The tokens of the leaf of the reader document.
    pub fn tokens(&self) -> &LeafTokens {
        &self.tokens
    }

    /// The tokens of the runs.
    pub fn runs(&self) -> &[RunToken] {
        &self.runs
    }

    /// For each leaf token, the index of its run token.
    pub fn map(&self) -> &[Option<u32>] {
        &self.map
    }
}

/// The layout model of a source document. Only [`crate::SceneBuilder`]
/// makes one.
#[derive(Debug, Clone)]
pub struct SceneDoc {
    pub(crate) tag: u32,
    pub(crate) family: Family,
    pub(crate) settings: DocSettings,
    pub(crate) defaults: DocDefaults,
    pub(crate) sections: Vec<Section>,
    pub(crate) section_ranges: Vec<Range<u32>>,
    pub(crate) stories: Vec<Story>,
    pub(crate) body: StoryId,
    pub(crate) paras: Vec<Paragraph>,
    pub(crate) para_places: Vec<ParaPlace>,
    pub(crate) tables: Vec<Table>,
    pub(crate) table_places: Vec<(StoryId, u32)>,
    pub(crate) cell_stories: Vec<Vec<StoryId>>,
    pub(crate) drawings: Vec<Drawing>,
    pub(crate) drawing_owner: Vec<StoryId>,
    pub(crate) drawing_story: Vec<Option<StoryId>>,
    pub(crate) drawing_anchor: Vec<Option<ParaId>>,
    pub(crate) next_box: Vec<Option<DrawingId>>,
    pub(crate) notes: Vec<Note>,
    pub(crate) note_stories: Vec<StoryId>,
    pub(crate) comments: Vec<Comment>,
    pub(crate) comment_parents: Vec<Option<CommentId>>,
    pub(crate) comment_stories: Vec<StoryId>,
    pub(crate) revisions: Vec<Revision>,
    pub(crate) styles: Vec<NamedStyle>,
    pub(crate) style_ids: HashMap<Text, StyleId>,
    pub(crate) style_names: HashMap<Text, StyleId>,
    pub(crate) role_styles: HashMap<Role, StyleId>,
    pub(crate) lists: Vec<ListInstance>,
    pub(crate) list_defs: Vec<ListDef>,
    pub(crate) fonts: Vec<FontFace>,
    pub(crate) run_formats: Vec<RunFormat>,
    pub(crate) para_formats: Vec<ParaFormat>,
    pub(crate) mirror: Vec<SourceNode>,
    pub(crate) leaves: HashMap<NodeIx, LeafSource>,
    pub(crate) cells: HashMap<(NodeIx, PandocCell), u32>,
    pub(crate) meta_roots: HashMap<Text, NodeIx>,
    pub(crate) table_rows: HashMap<NodeIx, Vec<u32>>,
}

impl SceneDoc {
    /// The format family.
    pub fn family(&self) -> Family {
        self.family
    }

    /// The document settings (`settings.xml`).
    pub fn settings(&self) -> &DocSettings {
        &self.settings
    }

    /// The format of a paragraph and of a run that has no style.
    pub fn defaults(&self) -> &DocDefaults {
        &self.defaults
    }

    /// The sections, in body order. There is at least one.
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    /// The id of the section at `index` of [`SceneDoc::sections`].
    pub fn section_id(&self, index: usize) -> Option<SectionId> {
        (index < self.sections.len()).then_some(SectionId {
            tag: self.tag,
            ix: index as u32,
        })
    }

    /// The section of `id`.
    ///
    /// # Panics
    ///
    /// Panics when the index of `id` is outside the sections of this scene.
    /// An id of a different scene with a smaller index gives a wrong section.
    pub fn section(&self, id: SectionId) -> &Section {
        self.sections.at(id.index())
    }

    /// The items of the body story that a section covers.
    pub fn section_body(&self, id: SectionId) -> Range<u32> {
        self.section_ranges[id.index()].clone()
    }

    /// Each story, in the order the builder made them.
    pub fn story_ids(&self) -> impl Iterator<Item = StoryId> + '_ {
        (0..self.stories.len() as u32).map(|ix| StoryId { tag: self.tag, ix })
    }

    /// The story of `id`.
    pub fn story(&self, id: StoryId) -> &Story {
        self.stories.at(id.index())
    }

    /// The body story.
    pub fn body(&self) -> StoryId {
        self.body
    }

    /// A paragraph.
    pub fn para(&self, id: ParaId) -> &Paragraph {
        self.paras.at(id.index())
    }

    /// The place of a paragraph.
    pub fn para_place(&self, id: ParaId) -> ParaPlace {
        self.para_places.copy_at(id.index())
    }

    /// The table of `id`.
    pub fn table(&self, id: TableId) -> &Table {
        self.tables.at(id.index())
    }

    /// The story and the index of a table in it.
    pub fn table_place(&self, id: TableId) -> (StoryId, u32) {
        self.table_places.copy_at(id.index())
    }

    /// The story of a cell of a table, by its index in [`Table::cells`].
    pub fn cell_story(&self, table: TableId, cell: u32) -> Option<StoryId> {
        self.cell_stories[table.index()].get(cell as usize).copied()
    }

    /// The Word cell of a Pandoc cell of a table node.
    pub fn cell_source(&self, table: NodeIx, cell: PandocCell) -> Option<u32> {
        self.cells.get(&(table, cell)).copied()
    }

    /// The number of cells of each row of the table at `table`, in the order
    /// of [`Slot::Cell`]. Empty for a node that is not a table.
    pub fn table_rows(&self, table: NodeIx) -> &[u32] {
        self.table_rows.get(&table).map_or(&[], Vec::as_slice)
    }

    /// The drawing of `id`.
    pub fn drawing(&self, id: DrawingId) -> &Drawing {
        self.drawings.at(id.index())
    }

    /// The ids of all drawings, in source order.
    pub fn drawing_ids(&self) -> impl Iterator<Item = DrawingId> + '_ {
        (0..self.drawings.len() as u32).map(|ix| DrawingId { tag: self.tag, ix })
    }

    /// The story that holds the anchor or the run of a drawing.
    pub fn drawing_owner(&self, id: DrawingId) -> StoryId {
        self.drawing_owner.copy_at(id.index())
    }

    /// The content story of a text box.
    pub fn text_box_story(&self, id: DrawingId) -> Option<StoryId> {
        self.drawing_story.copy_at(id.index())
    }

    /// The paragraph whose run holds the drawing.
    pub fn drawing_anchor(&self, id: DrawingId) -> Option<ParaId> {
        self.drawing_anchor.copy_at(id.index())
    }

    /// The next box of a text box chain.
    pub fn next_text_box(&self, id: DrawingId) -> Option<DrawingId> {
        self.next_box.copy_at(id.index())
    }

    /// The note of `id`.
    pub fn note(&self, id: NoteId) -> &Note {
        &self.notes[id.index()]
    }

    /// The story of a note.
    pub fn note_story(&self, id: NoteId) -> StoryId {
        self.note_stories[id.index()]
    }

    /// The comment of `id`.
    pub fn comment(&self, id: CommentId) -> &Comment {
        &self.comments[id.index()]
    }

    /// The comment that a comment replies to.
    pub fn comment_parent(&self, id: CommentId) -> Option<CommentId> {
        self.comment_parents[id.index()]
    }

    /// The story of a comment.
    pub fn comment_story(&self, id: CommentId) -> StoryId {
        self.comment_stories[id.index()]
    }

    /// A tracked change.
    pub fn revision(&self, id: RevisionId) -> &Revision {
        &self.revisions[id.index()]
    }

    /// The style of `id`.
    pub fn style(&self, id: StyleId) -> &NamedStyle {
        &self.styles[id.index()]
    }

    /// The style with a display name or a style id, for a `custom-style`
    /// value.
    pub fn style_named(&self, name: &str) -> Option<StyleId> {
        self.style_names
            .get(name)
            .or_else(|| self.style_ids.get(name))
            .copied()
    }

    /// The style of the source document for a role. `None` when the source
    /// has none: the layout crate then uses [`SceneDoc::defaults`].
    pub fn style_for(&self, role: Role) -> Option<&NamedStyle> {
        self.style_id_for(role).map(|id| self.style(id))
    }

    /// The id of the style for a role.
    pub fn style_id_for(&self, role: Role) -> Option<StyleId> {
        self.role_styles.get(&role).copied()
    }

    /// A list instance.
    pub fn list(&self, id: ListId) -> &ListInstance {
        self.lists.at(id.index())
    }

    /// A list definition.
    pub fn list_def(&self, id: ListDefId) -> &ListDef {
        self.list_defs.at(id.index())
    }

    /// A font face.
    pub fn font(&self, id: FontId) -> &FontFace {
        self.fonts.at(id.index())
    }

    /// The run format of `id`.
    pub fn run_format(&self, id: RunFormatId) -> &RunFormat {
        self.run_formats.at(id.index())
    }

    /// A paragraph format.
    pub fn para_format(&self, id: ParaFormatId) -> &ParaFormat {
        self.para_formats.at(id.index())
    }

    /// The key mirror: each block, term and meta value of the reader
    /// document, in the order of [`crate::tree::nodes`].
    pub fn mirror(&self) -> &[SourceNode] {
        &self.mirror
    }

    /// A node of the mirror.
    pub fn node(&self, ix: NodeIx) -> &SourceNode {
        self.mirror.at(ix.index())
    }

    /// The id of the node at `index` of the mirror.
    pub fn node_ix(&self, index: usize) -> Option<NodeIx> {
        (index < self.mirror.len()).then_some(NodeIx(index as u32))
    }

    /// The tokens and the source map of a leaf with a paragraph source.
    pub fn leaf(&self, ix: NodeIx) -> Option<&LeafSource> {
        self.leaves.get(&ix)
    }

    /// The mirror node of a root meta value.
    pub fn meta_root(&self, key: &str) -> Option<NodeIx> {
        self.meta_roots.get(key).copied()
    }

    /// The paragraphs of an attach, in order.
    pub fn attach_paras<'a>(&'a self, attach: &'a Attach) -> impl Iterator<Item = ParaId> + 'a {
        let pieces: &[ParaPiece] = match attach {
            Attach::Paras { pieces } => pieces.get(),
            _ => &[],
        };
        pieces.iter().map(|piece| piece.para)
    }

    /// The section of a paragraph.
    pub fn para_section(&self, id: ParaId) -> Option<SectionId> {
        self.para_places.at(id.index()).section
    }

    /// The id of the first section in body order.
    pub fn first_section(&self) -> SectionId {
        SectionId {
            tag: self.tag,
            ix: 0,
        }
    }
}
