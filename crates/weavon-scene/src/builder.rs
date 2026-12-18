//! The builder of a scene.

use std::collections::HashMap;
use std::fmt;
use std::mem::size_of;
use std::ops::Range;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::align::{Budget, Edit, SearchLimits, myers};
use weavon_ast::{Block, Pandoc, Text};

use crate::doc::{
    Attach, Content, Family, LeafSource, ParaPlace, SceneDoc, SourceNode, Story, StoryKind,
};
use crate::ids::{
    CommentId, DrawingId, FontId, ListDefId, ListId, NodeIx, NoteId, ParaFormatId, ParaId,
    RevisionId, RunFormatId, SectionId, StoryId, StyleId, TableId, next_tag,
};
use crate::page::{DocDefaults, DocSettings, Section, SectionKind};
use crate::para::{FontFace, ParaFormat, Paragraph, RunFormat, RunKind};
use crate::style::{Comment, ListDef, ListInstance, NamedStyle, Note, Revision, Role, StyleBody};
use crate::table::{Drawing, DrawingContent, Table};
use crate::tokens::{RunTokenizer, image_key, node_tokens};
use crate::tree::{self, MetaPath, NodeRef, PandocCell, PathIndex, Slot, TreePath, table_rows};

/// The result of [`SceneBuilder::finish`].
#[non_exhaustive]
#[derive(Debug)]
pub struct Built {
    /// The layout model of the source document.
    pub scene: SceneDoc,
    /// The source facts that the builder normalized.
    pub warnings: Vec<SceneWarning>,
    /// The faults of the calling code that `finish` found: an attach to a
    /// path that does not exist or to a node of the wrong kind. `finish`
    /// drops each such attach.
    pub faults: Vec<SceneError>,
}

/// A source fact that the builder normalized, as Word draws it.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneWarning {
    /// The name, for example `scene-style-duplicate`.
    pub name: &'static str,
    /// A description of the fact, for a person.
    pub detail: Text,
}

/// A fault of the calling code. A fact of a source file is never one of
/// these.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SceneError {
    /// An id of a different builder.
    ForeignId,
    /// A tree path that does not exist in the document of `finish`.
    NoSuchPath {
        /// The tree path that has no node.
        path: TreePath,
    },
    /// A meta path that does not exist in the document of `finish`.
    NoSuchMeta {
        /// The meta path that has no value.
        path: MetaPath,
    },
    /// An attach of a kind that does not fit the node at its path.
    AttachKind {
        /// The tree path of the node that the attach does not fit.
        path: TreePath,
    },
    /// A run range outside its paragraph.
    RunsOutside {
        /// The paragraph.
        para: ParaId,
    },
    /// Two pieces of one paragraph that overlap.
    PiecesOverlap {
        /// The paragraph.
        para: ParaId,
    },
    /// A table cell outside the grid or over another cell, or a cell of
    /// [`SceneBuilder::attach_cell`] that does not exist.
    CellOutside {
        /// The index of the cell.
        cell: u32,
    },
    /// The scene reached its memory budget.
    Budget {
        /// The budget in bytes.
        max_bytes: u64,
    },
}

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ForeignId => f.write_str("an id of a different scene builder"),
            Self::NoSuchPath { path } => write!(f, "no tree node at {:?}", path.steps()),
            Self::NoSuchMeta { path } => write!(f, "no meta value at {path:?}"),
            Self::AttachKind { path } => {
                write!(f, "the attach does not fit the node at {:?}", path.steps())
            }
            Self::RunsOutside { para } => write!(f, "runs outside paragraph {}", para.ix),
            Self::PiecesOverlap { para } => {
                write!(f, "two pieces of paragraph {} overlap", para.ix)
            }
            Self::CellOutside { cell } => write!(f, "cell {cell} is outside its table"),
            Self::Budget { max_bytes } => write!(f, "the scene is above {max_bytes} bytes"),
        }
    }
}

impl std::error::Error for SceneError {}

const SOURCE_MAP: SearchLimits = SearchLimits {
    max_edit_distance: 64,
    max_work: usize::MAX,
};

/// Builds a [`SceneDoc`]. Each method that adds an object returns its id.
/// The builder charges each object to a budget of bytes.
pub struct SceneBuilder {
    doc: SceneDoc,
    used: u64,
    max: u64,
    warnings: Vec<SceneWarning>,
    run_index: HashMap<RunFormat, RunFormatId>,
    para_index: HashMap<ParaFormat, ParaFormatId>,
    font_index: HashMap<Text, FontId>,
    attaches: Vec<(TreePath, Attach)>,
    meta_attaches: Vec<(MetaPath, Attach)>,
    cell_attaches: Vec<(TreePath, PandocCell, u32)>,
    claimed: HashMap<u32, Vec<Range<u32>>>,
    box_prev: Vec<Option<DrawingId>>,
    section_start: u32,
}

impl SceneBuilder {
    /// A builder with a budget of `max_bytes`. The defaults are the Word
    /// built-in formats until [`SceneBuilder::defaults`] sets others.
    pub fn new(family: Family, settings: DocSettings, max_bytes: u64) -> Self {
        let tag = next_tag();
        let body = StoryId { tag, ix: 0 };
        let defaults = DocDefaults::new(ParaFormatId { tag, ix: 0 }, RunFormatId { tag, ix: 0 });
        let doc = SceneDoc {
            tag,
            family,
            settings,
            defaults,
            sections: Vec::new(),
            section_ranges: Vec::new(),
            stories: vec![Story {
                kind: StoryKind::Body,
                items: Vec::new(),
            }],
            body,
            paras: Vec::new(),
            para_places: Vec::new(),
            tables: Vec::new(),
            table_places: Vec::new(),
            cell_stories: Vec::new(),
            drawings: Vec::new(),
            drawing_owner: Vec::new(),
            drawing_story: Vec::new(),
            drawing_anchor: Vec::new(),
            next_box: Vec::new(),
            notes: Vec::new(),
            note_stories: Vec::new(),
            comments: Vec::new(),
            comment_parents: Vec::new(),
            comment_stories: Vec::new(),
            revisions: Vec::new(),
            styles: Vec::new(),
            style_ids: HashMap::new(),
            style_names: HashMap::new(),
            role_styles: HashMap::new(),
            lists: Vec::new(),
            list_defs: Vec::new(),
            fonts: Vec::new(),
            run_formats: vec![RunFormat::default()],
            para_formats: vec![ParaFormat::default()],
            mirror: Vec::new(),
            leaves: HashMap::new(),
            cells: HashMap::new(),
            meta_roots: HashMap::new(),
            table_rows: HashMap::new(),
        };
        let mut builder = Self {
            doc,
            used: 0,
            max: max_bytes,
            warnings: Vec::new(),
            run_index: HashMap::new(),
            para_index: HashMap::new(),
            font_index: HashMap::new(),
            attaches: Vec::new(),
            meta_attaches: Vec::new(),
            cell_attaches: Vec::new(),
            claimed: HashMap::new(),
            box_prev: Vec::new(),
            section_start: 0,
        };
        builder.run_index.insert(RunFormat::default(), defaults.run);
        builder
            .para_index
            .insert(ParaFormat::default(), defaults.para);
        builder
    }

    fn tag(&self) -> u32 {
        self.doc.tag
    }

    /// The body story.
    pub fn body(&self) -> StoryId {
        self.doc.body
    }

    /// The defaults so far.
    pub fn current_defaults(&self) -> DocDefaults {
        self.doc.defaults
    }

    #[cfg(test)]
    pub(crate) fn text_box_story(&self, id: DrawingId) -> StoryId {
        self.doc.drawing_story[id.index()].unwrap_or(self.doc.body)
    }

    fn charge(&mut self, bytes: usize) -> Result<(), SceneError> {
        let used = self.used.saturating_add(bytes as u64);
        if used > self.max {
            return Err(SceneError::Budget {
                max_bytes: self.max,
            });
        }
        self.used = used;
        Ok(())
    }

    fn warn(&mut self, name: &'static str, detail: impl Into<Text>) {
        self.warnings.push(SceneWarning {
            name,
            detail: detail.into(),
        });
    }

    fn check(&self, tag: u32, ix: u32, len: usize) -> Result<(), SceneError> {
        if tag == self.tag() && (ix as usize) < len {
            Ok(())
        } else {
            Err(SceneError::ForeignId)
        }
    }

    fn check_story(&self, id: StoryId) -> Result<(), SceneError> {
        self.check(id.tag, id.ix, self.doc.stories.len())
    }

    fn check_run_format(&self, id: RunFormatId) -> Result<(), SceneError> {
        self.check(id.tag, id.ix, self.doc.run_formats.len())
    }

    fn check_para_format(&self, id: ParaFormatId) -> Result<(), SceneError> {
        self.check(id.tag, id.ix, self.doc.para_formats.len())
    }

    fn check_style(&self, id: StyleId) -> Result<(), SceneError> {
        self.check(id.tag, id.ix, self.doc.styles.len())
    }

    fn check_list(&self, id: ListId) -> Result<(), SceneError> {
        self.check(id.tag, id.ix, self.doc.lists.len())
    }

    fn check_revision(&self, id: Option<RevisionId>) -> Result<(), SceneError> {
        match id {
            Some(id) => self.check(id.tag, id.ix, self.doc.revisions.len()),
            None => Ok(()),
        }
    }

    fn check_drawing(&self, id: DrawingId) -> Result<(), SceneError> {
        self.check(id.tag, id.ix, self.doc.drawings.len())
    }

    fn check_table(&self, id: TableId) -> Result<(), SceneError> {
        self.check(id.tag, id.ix, self.doc.tables.len())
    }

    fn check_para(&self, id: ParaId) -> Result<(), SceneError> {
        self.check(id.tag, id.ix, self.doc.paras.len())
    }

    fn check_fonts(&self, format: &RunFormat) -> Result<(), SceneError> {
        let fonts = &format.fonts;
        for font in [fonts.ascii, fonts.h_ansi, fonts.east_asia, fonts.cs]
            .into_iter()
            .flatten()
        {
            self.check(font.tag, font.ix, self.doc.fonts.len())?;
        }
        if let Some(style) = format.style {
            self.check_style(style)?;
        }
        Ok(())
    }

    fn new_story(&mut self, kind: StoryKind) -> Result<StoryId, SceneError> {
        self.charge(size_of::<Story>())?;
        let id = StoryId {
            tag: self.tag(),
            ix: self.doc.stories.len() as u32,
        };
        self.doc.stories.push(Story {
            kind,
            items: Vec::new(),
        });
        Ok(id)
    }

    /// Sets the format of a paragraph and of a run that has no style
    /// (`w:docDefaults`).
    pub fn defaults(
        &mut self,
        para: ParaFormat,
        run: RunFormat,
    ) -> Result<DocDefaults, SceneError> {
        let para = self.para_format(para)?;
        let run = self.run_format(run)?;
        self.doc.defaults = DocDefaults::new(para, run);
        Ok(self.doc.defaults)
    }

    /// Adds a font face, or returns the face with the same name.
    pub fn font(&mut self, face: FontFace) -> Result<FontId, SceneError> {
        if let Some(id) = self.font_index.get(&face.name) {
            return Ok(*id);
        }
        self.charge(size_of::<FontFace>() + face.name.len())?;
        let id = FontId {
            tag: self.tag(),
            ix: self.doc.fonts.len() as u32,
        };
        self.font_index.insert(face.name.clone(), id);
        self.doc.fonts.push(face);
        Ok(id)
    }

    /// Adds a run format, or returns the equal format.
    pub fn run_format(&mut self, format: RunFormat) -> Result<RunFormatId, SceneError> {
        if let Some(id) = self.run_index.get(&format) {
            return Ok(*id);
        }
        self.check_fonts(&format)?;
        self.charge(2 * size_of::<RunFormat>())?;
        let id = RunFormatId {
            tag: self.tag(),
            ix: self.doc.run_formats.len() as u32,
        };
        self.run_index.insert(format.clone(), id);
        self.doc.run_formats.push(format);
        Ok(id)
    }

    /// Adds a paragraph format, or returns the equal format.
    pub fn para_format(&mut self, format: ParaFormat) -> Result<ParaFormatId, SceneError> {
        if let Some(id) = self.para_index.get(&format) {
            return Ok(*id);
        }
        let tabs = std::mem::size_of_val(format.tabs.get());
        self.charge(2 * (size_of::<ParaFormat>() + tabs))?;
        let id = ParaFormatId {
            tag: self.tag(),
            ix: self.doc.para_formats.len() as u32,
        };
        self.para_index.insert(format.clone(), id);
        self.doc.para_formats.push(format);
        Ok(id)
    }

    /// Adds a style. A second style with the same `w:styleId` is a source
    /// fact: the first one stays, and the warning is
    /// `scene-style-duplicate`.
    pub fn style(&mut self, style: NamedStyle) -> Result<StyleId, SceneError> {
        if let Some(id) = self.doc.style_ids.get(&style.id) {
            let id = *id;
            self.warn("scene-style-duplicate", style.id);
            return Ok(id);
        }
        match &style.body {
            StyleBody::Paragraph { para, run, list } => {
                self.check_para_format(*para)?;
                self.check_run_format(*run)?;
                if let Some(list) = list {
                    self.check_list(list.list)?;
                }
            }
            StyleBody::Character { run } => self.check_run_format(*run)?,
            StyleBody::Table { para, run, .. } => {
                self.check_para_format(*para)?;
                self.check_run_format(*run)?;
            }
            StyleBody::Numbering { list } => {
                self.check(list.tag, list.ix, self.doc.list_defs.len())?
            }
        }
        self.charge(size_of::<NamedStyle>() + 2 * (style.id.len() + style.name.len()))?;
        let id = StyleId {
            tag: self.tag(),
            ix: self.doc.styles.len() as u32,
        };
        self.doc.style_ids.insert(style.id.clone(), id);
        self.doc.style_names.entry(style.name.clone()).or_insert(id);
        self.doc.styles.push(style);
        Ok(id)
    }

    /// Sets the style of the source document for a role, for example the
    /// style `Heading1` for `Role::Heading { level: 1 }`.
    pub fn role_style(&mut self, role: Role, style: StyleId) -> Result<(), SceneError> {
        self.check_style(style)?;
        self.charge(size_of::<(Role, StyleId)>())?;
        self.doc.role_styles.insert(role, style);
        Ok(())
    }

    /// Adds a list definition.
    pub fn list_def(&mut self, def: ListDef) -> Result<ListDefId, SceneError> {
        for level in &def.levels {
            self.check_run_format(level.format)?;
            self.check_para_format(level.para)?;
        }
        let text: usize = def.levels.iter().map(|l| l.pattern.len()).sum();
        self.charge(size_of::<ListDef>() + text)?;
        let id = ListDefId {
            tag: self.tag(),
            ix: self.doc.list_defs.len() as u32,
        };
        self.doc.list_defs.push(def);
        Ok(id)
    }

    /// Adds a list instance.
    pub fn list(&mut self, instance: ListInstance) -> Result<ListId, SceneError> {
        self.check(instance.def.tag, instance.def.ix, self.doc.list_defs.len())?;
        self.charge(size_of::<ListInstance>())?;
        let id = ListId {
            tag: self.tag(),
            ix: self.doc.lists.len() as u32,
        };
        self.doc.lists.push(instance);
        Ok(id)
    }

    /// Adds a tracked change.
    pub fn revision(&mut self, revision: Revision) -> Result<RevisionId, SceneError> {
        self.charge(size_of::<Revision>() + revision.author.len())?;
        let id = RevisionId {
            tag: self.tag(),
            ix: self.doc.revisions.len() as u32,
        };
        self.doc.revisions.push(revision);
        Ok(id)
    }

    /// Adds a comment and its story. `parent` is a comment that exists
    /// already, so a reply cycle cannot be built.
    pub fn comment(
        &mut self,
        comment: Comment,
        parent: Option<CommentId>,
    ) -> Result<(CommentId, StoryId), SceneError> {
        if let Some(parent) = parent {
            self.check(parent.tag, parent.ix, self.doc.comments.len())?;
        }
        self.charge(size_of::<Comment>() + comment.author.len())?;
        let id = CommentId {
            tag: self.tag(),
            ix: self.doc.comments.len() as u32,
        };
        let story = self.new_story(StoryKind::Comment { comment: id })?;
        self.doc.comments.push(comment);
        self.doc.comment_parents.push(parent);
        self.doc.comment_stories.push(story);
        Ok((id, story))
    }

    /// Adds a note and its story.
    pub fn note(&mut self, note: Note) -> Result<(NoteId, StoryId), SceneError> {
        self.charge(size_of::<Note>())?;
        let id = NoteId {
            tag: self.tag(),
            ix: self.doc.notes.len() as u32,
        };
        let story = self.new_story(StoryKind::Note { note: id })?;
        self.doc.notes.push(note);
        self.doc.note_stories.push(story);
        Ok((id, story))
    }

    /// Adds a header story.
    pub fn header(&mut self) -> Result<StoryId, SceneError> {
        self.new_story(StoryKind::Header)
    }

    /// Adds a footer story.
    pub fn footer(&mut self) -> Result<StoryId, SceneError> {
        self.new_story(StoryKind::Footer)
    }

    /// Adds a drawing whose run or anchor is in `story`. A text box gets its
    /// own content story.
    pub fn drawing(
        &mut self,
        story: StoryId,
        drawing: Drawing,
    ) -> Result<(DrawingId, Option<StoryId>), SceneError> {
        self.check_story(story)?;
        if let crate::table::DrawingPlacement::InGroup { group, .. } = drawing.placement {
            self.check_drawing(group)?;
        }
        self.charge(size_of::<Drawing>())?;
        let id = DrawingId {
            tag: self.tag(),
            ix: self.doc.drawings.len() as u32,
        };
        let content = match drawing.content {
            DrawingContent::TextBox { .. } => {
                Some(self.new_story(StoryKind::TextBox { drawing: id })?)
            }
            _ => None,
        };
        self.doc.drawings.push(drawing);
        self.doc.drawing_owner.push(story);
        self.doc.drawing_story.push(content);
        self.doc.drawing_anchor.push(None);
        self.doc.next_box.push(None);
        self.box_prev.push(None);
        Ok((id, content))
    }

    /// Sets the next box of a text box chain, after both boxes exist. A link
    /// that makes a cycle or a second predecessor, or that joins a drawing
    /// that is not a text box, is a source fact: the link is dropped, and
    /// the warning is `scene-text-box-link`.
    pub fn link_text_boxes(&mut self, from: DrawingId, to: DrawingId) -> Result<(), SceneError> {
        self.check_drawing(from)?;
        self.check_drawing(to)?;
        let is_box = |id: DrawingId| self.doc.drawing_story[id.index()].is_some();
        if !is_box(from) || !is_box(to) || from == to {
            self.warn("scene-text-box-link", "not two text boxes");
            return Ok(());
        }
        if self.box_prev[to.index()].is_some() || self.doc.next_box[from.index()].is_some() {
            self.warn("scene-text-box-link", "a second link");
            return Ok(());
        }
        let mut at = Some(to);
        let mut steps = 0;
        while let Some(next) = at {
            if next == from || steps > self.doc.drawings.len() {
                self.warn("scene-text-box-link", "a cycle");
                return Ok(());
            }
            at = self.doc.next_box[next.index()];
            steps += 1;
        }
        self.doc.next_box[from.index()] = Some(to);
        self.box_prev[to.index()] = Some(from);
        Ok(())
    }

    fn check_runs(&self, para: &Paragraph) -> Result<(), SceneError> {
        for run in &para.runs {
            self.check_run_format(run.format)?;
            self.check_revision(run.revision)?;
            match &run.kind {
                RunKind::NoteRef { note } => self.check(note.tag, note.ix, self.doc.notes.len())?,
                RunKind::Drawing { drawing } => self.check_drawing(*drawing)?,
                RunKind::CommentStart { comment }
                | RunKind::CommentEnd { comment }
                | RunKind::CommentRef { comment } => {
                    self.check(comment.tag, comment.ix, self.doc.comments.len())?
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Adds a paragraph at the end of `story`.
    pub fn para(&mut self, story: StoryId, para: Paragraph) -> Result<ParaId, SceneError> {
        self.check_story(story)?;
        if let Some(style) = para.style {
            self.check_style(style)?;
        }
        self.check_para_format(para.format)?;
        self.check_run_format(para.mark)?;
        if let Some(list) = &para.list {
            self.check_list(list.list.list)?;
        }
        self.check_revision(para.revision)?;
        self.check_runs(&para)?;
        let text: usize = para
            .runs
            .iter()
            .map(|run| match &run.kind {
                RunKind::Text { text } => text.len(),
                RunKind::Math { omml, .. } => omml.len(),
                RunKind::FieldBegin { instruction, .. } => instruction.len(),
                _ => 0,
            })
            .sum();
        let bytes = size_of::<Paragraph>()
            + size_of::<ParaPlace>()
            + size_of::<Content>()
            + para.runs.len() * size_of::<crate::para::Run>()
            + text;
        self.charge(bytes)?;
        let id = ParaId {
            tag: self.tag(),
            ix: self.doc.paras.len() as u32,
        };
        for run in &para.runs {
            if let RunKind::Drawing { drawing } = run.kind {
                let anchor = self.doc.drawing_anchor.at_mut(drawing.index());
                anchor.get_or_insert(id);
            }
        }
        let items = &mut self.doc.stories[story.index()].items;
        let index = items.len() as u32;
        items.push(Content::Para { para: id });
        self.doc.paras.push(para);
        self.doc.para_places.push(ParaPlace {
            story,
            index,
            section: None,
        });
        Ok(id)
    }

    /// Adds a table at the end of `story`, with one story for each cell.
    pub fn table(
        &mut self,
        story: StoryId,
        table: Table,
    ) -> Result<(TableId, Vec<StoryId>), SceneError> {
        self.check_story(story)?;
        let bytes = size_of::<Table>()
            + std::mem::size_of_val(table.grid())
            + std::mem::size_of_val(table.rows())
            + std::mem::size_of_val(table.cells());
        self.charge(bytes)?;
        let id = TableId {
            tag: self.tag(),
            ix: self.doc.tables.len() as u32,
        };
        let mut cells = Vec::with_capacity(table.cells().len());
        for cell in 0..table.cells().len() as u32 {
            cells.push(self.new_story(StoryKind::Cell { table: id, cell })?);
        }
        let items = &mut self.doc.stories[story.index()].items;
        let index = items.len() as u32;
        items.push(Content::Table { table: id });
        self.doc.tables.push(table);
        self.doc.table_places.push((story, index));
        self.doc.cell_stories.push(cells.clone());
        Ok((id, cells))
    }

    /// Ends a section. It covers the body items since the end of the section
    /// before.
    pub fn end_section(&mut self, section: Section) -> Result<SectionId, SceneError> {
        self.charge(size_of::<Section>() + size_of::<Range<u32>>())?;
        let id = SectionId {
            tag: self.tag(),
            ix: self.doc.sections.len() as u32,
        };
        let end = self.doc.stories.at(0).items.len() as u32;
        self.doc.section_ranges.push(self.section_start..end);
        self.doc.sections.push(section);
        self.section_start = end;
        Ok(id)
    }

    fn check_attach(&mut self, attach: &Attach) -> Result<(), SceneError> {
        match attach {
            Attach::Paras { pieces } => {
                for piece in pieces.get() {
                    self.check_para(piece.para)?;
                    let runs = self.doc.paras.at(piece.para.index()).runs.len() as u32;
                    if piece.runs.start > piece.runs.end || piece.runs.end > runs {
                        return Err(SceneError::RunsOutside { para: piece.para });
                    }
                    let claimed = self.claimed.entry(piece.para.ix).or_default();
                    let overlaps = claimed.iter().any(|r| {
                        r.start < piece.runs.end && piece.runs.start < r.end || r == &piece.runs
                    });
                    if overlaps {
                        return Err(SceneError::PiecesOverlap { para: piece.para });
                    }
                    claimed.push(piece.runs.clone());
                }
                let bytes = std::mem::size_of_val(pieces.get());
                self.charge(size_of::<(TreePath, Attach)>() + bytes)
            }
            Attach::Table { table } => {
                self.check_table(*table)?;
                self.charge(size_of::<(TreePath, Attach)>())
            }
            Attach::Drawing { drawing } => {
                self.check_drawing(*drawing)?;
                self.charge(size_of::<(TreePath, Attach)>())
            }
        }
    }

    /// Joins the node at `path` of the reader document to its source.
    pub fn attach(&mut self, path: TreePath, attach: Attach) -> Result<(), SceneError> {
        self.check_attach(&attach)?;
        self.attaches.push((path, attach));
        Ok(())
    }

    /// Joins a cell of the table at `table` to the cell `word_cell` of its
    /// scene table (an index in [`Table::cells`]). A Pandoc cell with no
    /// call is a cell that Pandoc made.
    pub fn attach_cell(
        &mut self,
        table: TreePath,
        cell: PandocCell,
        word_cell: u32,
    ) -> Result<(), SceneError> {
        self.charge(size_of::<(TreePath, PandocCell, u32)>())?;
        self.cell_attaches.push((table, cell, word_cell));
        Ok(())
    }

    /// Joins the meta value at `path` to its source paragraphs.
    pub fn attach_meta(&mut self, path: MetaPath, attach: Attach) -> Result<(), SceneError> {
        self.check_attach(&attach)?;
        self.meta_attaches.push((path, attach));
        Ok(())
    }

    /// Ends the scene. `doc` is the reader document. `finish` never fails:
    /// an attach that the checks refuse is dropped and listed in
    /// [`Built::faults`].
    pub fn finish(mut self, doc: &Pandoc) -> Built {
        if self.doc.sections.is_empty() {
            let section = Section::new(SectionKind::Word {
                section: Box::default(),
            });
            let _ = self.end_section(section);
        }
        let body_len = self.doc.stories.at(0).items.len() as u32;
        if let Some(last) = self.doc.section_ranges.last_mut() {
            last.end = body_len;
        }
        self.place_sections();
        let mut faults = Vec::new();
        let nodes = tree::nodes(doc);
        let mirror_bytes = nodes.len() * (size_of::<SourceNode>() + size_of::<(u32, Slot, u32)>());
        if self.charge(mirror_bytes).is_err() {
            self.warn("scene-budget", "the key mirror is above the budget");
            return self.built(faults);
        }
        let index = PathIndex::new(&nodes);
        let mut attach: Vec<Option<Attach>> = vec![None; nodes.len()];
        for (path, value) in std::mem::take(&mut self.attaches) {
            match index.resolve(&path) {
                None => faults.push(SceneError::NoSuchPath { path }),
                Some(at) if !fits(nodes.at(at as usize), &value) => {
                    faults.push(SceneError::AttachKind { path })
                }
                Some(at) => *attach.at_mut(at as usize) = Some(value),
            }
        }
        for (path, value) in std::mem::take(&mut self.meta_attaches) {
            match index.resolve_meta(doc, &path) {
                Some(at) if fits(&nodes[at as usize], &value) => attach[at as usize] = Some(value),
                _ => faults.push(SceneError::NoSuchMeta { path }),
            }
        }
        let mirror: Vec<SourceNode> = nodes
            .iter()
            .zip(attach)
            .map(|(node, attach)| SourceNode {
                key: node.key,
                role: node.role,
                kind: node.kind(),
                parent: node.parent.map(NodeIx),
                slot: node.slot,
                index: node.index,
                end: NodeIx(node.end),
                attach,
                custom_style: node
                    .custom_style
                    .and_then(|name| self.doc.style_named(name)),
                transparent: node.is_transparent(),
            })
            .collect();
        self.doc.mirror = mirror;
        for (path, cell, word_cell) in std::mem::take(&mut self.cell_attaches) {
            match self.resolve_cell(&nodes, &index, &path, cell, word_cell) {
                Ok(at) => {
                    self.doc.cells.insert((NodeIx(at), cell), word_cell);
                }
                Err(fault) => faults.push(fault),
            }
        }
        for (i, node) in nodes.iter().enumerate() {
            if let NodeRef::Block(Block::Table(table)) = node.node {
                let rows = tree::table_shape(table);
                if self.charge(size_of_val(rows.as_slice())).is_err() {
                    self.warn("scene-budget", "the table shapes are above the budget");
                    return self.built(faults);
                }
                self.doc.table_rows.insert(NodeIx(i as u32), rows);
            }
            if node.parent.is_none()
                && let Slot::Meta { key } = node.slot
                && let Some(name) = doc.meta.0.keys().nth(key as usize)
            {
                self.doc.meta_roots.insert(name.clone(), NodeIx(i as u32));
            }
        }
        if self.leaf_sources(&nodes).is_err() {
            self.warn("scene-budget", "the leaf tokens are above the budget");
            self.doc.leaves.clear();
            for node in &mut self.doc.mirror {
                node.attach = None;
            }
            self.doc.cells.clear();
        }
        self.built(faults)
    }

    fn built(self, faults: Vec<SceneError>) -> Built {
        Built {
            scene: self.doc,
            warnings: self.warnings,
            faults,
        }
    }

    fn resolve_cell(
        &self,
        nodes: &[tree::TreeNode<'_>],
        index: &PathIndex,
        path: &TreePath,
        cell: PandocCell,
        word_cell: u32,
    ) -> Result<u32, SceneError> {
        let at = index
            .resolve(path)
            .ok_or_else(|| SceneError::NoSuchPath { path: path.clone() })?;
        let NodeRef::Block(Block::Table(tree_table)) = nodes.at(at as usize).node else {
            return Err(SceneError::AttachKind { path: path.clone() });
        };
        let Some(Attach::Table { table }) = &self.doc.mirror[at as usize].attach else {
            return Err(SceneError::AttachKind { path: path.clone() });
        };
        let exists = table_rows(tree_table)
            .nth(cell.row as usize)
            .is_some_and(|row| (cell.col as usize) < row.cells.len());
        if !exists || word_cell as usize >= self.doc.tables.at(table.index()).cells().len() {
            return Err(SceneError::CellOutside { cell: word_cell });
        }
        Ok(at)
    }

    fn place_sections(&mut self) {
        let mut body_section = Vec::with_capacity(self.doc.stories.at(0).items.len());
        for (s, range) in self.doc.section_ranges.iter().enumerate() {
            for _ in range.clone() {
                body_section.push(SectionId {
                    tag: self.doc.tag,
                    ix: s as u32,
                });
            }
        }
        let limit = self.doc.stories.len() + 1;
        for p in 0..self.doc.paras.len() {
            let place = self.doc.para_places.copy_at(p);
            let (mut story, mut index) = (place.story, place.index);
            let mut section = None;
            for _ in 0..limit {
                match self.doc.stories.at(story.index()).kind {
                    StoryKind::Body => {
                        section = body_section.get(index as usize).copied();
                        break;
                    }
                    StoryKind::Cell { table, .. } => {
                        (story, index) = self.doc.table_places.copy_at(table.index());
                    }
                    StoryKind::TextBox { drawing } => {
                        let Some(anchor) = self.doc.drawing_anchor.copy_at(drawing.index()) else {
                            break;
                        };
                        let up = self.doc.para_places.copy_at(anchor.index());
                        (story, index) = (up.story, up.index);
                    }
                    _ => break,
                }
            }
            self.doc.para_places[p].section = section;
        }
    }

    fn leaf_sources(&mut self, nodes: &[tree::TreeNode<'_>]) -> Result<(), SceneError> {
        for (i, node) in nodes.iter().enumerate() {
            let Some(Attach::Paras { pieces }) = &self.doc.mirror[i].attach else {
                continue;
            };
            let Some(tokens) = node_tokens(node) else {
                continue;
            };
            let doc = &self.doc;
            let image = |drawing: DrawingId| match &doc.drawings[drawing.index()].content {
                DrawingContent::Picture { src } => Some(image_key(src)),
                _ => None,
            };
            let mut runs = RunTokenizer::new(&image);
            for (k, piece) in pieces.get().iter().enumerate() {
                if k > 0 {
                    let prev = pieces.get().at(k - 1);
                    runs.para_end(prev.para, crate::tokens::RunPos::new(prev.runs.end, 0));
                }
                runs.runs(
                    piece.para,
                    &doc.paras[piece.para.index()].runs,
                    piece.runs.clone(),
                );
            }
            let runs = runs.out;
            let map = source_map(tokens.tokens(), &runs);
            let bytes = tokens.bytes()
                + runs.len() * size_of::<crate::tokens::RunToken>()
                + map.len() * size_of::<Option<u32>>();
            self.charge(bytes)?;
            self.doc
                .leaves
                .insert(NodeIx(i as u32), LeafSource { tokens, runs, map });
        }
        Ok(())
    }
}

fn fits(node: &tree::TreeNode<'_>, attach: &Attach) -> bool {
    match attach {
        Attach::Paras { .. } => node.is_leaf(),
        Attach::Table { .. } => matches!(node.node, NodeRef::Block(Block::Table(_))),
        Attach::Drawing { .. } => matches!(
            node.node,
            NodeRef::Block(Block::HorizontalRule | Block::Para(_) | Block::Plain(_))
        ),
    }
}

pub(crate) fn source_map(
    tokens: &[crate::tokens::Token],
    runs: &[crate::tokens::RunToken],
) -> Vec<Option<u32>> {
    let (n, m) = (tokens.len(), runs.len());
    let mut map = vec![None; n];
    let shorter = n.min(m);
    let prefix = (0..shorter)
        .take_while(|&i| runs[i].matches(&tokens[i]))
        .count();
    let suffix = (0..shorter - prefix)
        .take_while(|&i| runs.at(m - 1 - i).matches(tokens.at(n - 1 - i)))
        .count();
    for (i, slot) in map.iter_mut().enumerate().take(prefix) {
        *slot = Some(i as u32);
    }
    for i in 0..suffix {
        *map.at_mut(n - 1 - i) = Some((m - 1 - i) as u32);
    }
    let (mid_n, mid_m) = (n - prefix - suffix, m - prefix - suffix);
    if mid_n == 0 || mid_m == 0 {
        return map;
    }
    let mut yes = || true;
    let mut budget = Budget::new(usize::MAX, &mut yes);
    let eq = |i: usize, j: usize| runs.at(prefix + j).matches(tokens.at(prefix + i));
    if let Some(edits) = myers(mid_n, mid_m, SOURCE_MAP, &mut budget, eq) {
        let (mut i, mut j) = (prefix, prefix);
        for edit in edits {
            match edit {
                Edit::Same => {
                    *map.at_mut(i) = Some(j as u32);
                    i += 1;
                    j += 1;
                }
                Edit::Old => i += 1,
                Edit::New => j += 1,
            }
        }
    }
    map
}
