use std::collections::HashMap;

use weavon_align::{TreeIx, link};
use weavon_ast::{Block, Pandoc, Table};
use weavon_scene::tree::{NodeRef, PandocCell, table_shape};
use weavon_scene::{
    Align as SourceAlign, Attach, Border, BreakKind, ColorRef, Columns, FieldKind, HeaderSet,
    Indent, Length, LineSpacing, NodeIx, ParaFormat, Paragraph, Run, RunKind, SceneDoc,
    SectionKind, SectionStart, SignedLength, Space, StoryId, WordSection,
};

use weavon_core::Context;

use super::css::PageRule;
use super::font::Rgb;
use super::hyphen::Hyphens;
use super::layout::{Align, Settings};
use super::options::{EmbeddedPdfOptions, PageSize};

const HALF_EMU_PER_POINT: f64 = 25_400.0;

/// The narrowest text column that a source indent leaves, in points.
const MIN_INDENTED_WIDTH: f64 = 36.0;

/// The height of a line with single spacing, as a factor of the font size.
/// Word takes it from the font. It is about 1.15 for Times New Roman and
/// its metric twins, and about 1.22 for Calibri.
pub(super) const SINGLE_LINE: f64 = 1.15;

/// The largest font size of Word, 1,638 points.
const MAX_SIZE: f64 = 1638.0;

/// The space of HTML auto spacing (`w:beforeAutospacing` and
/// `w:afterAutospacing`), 14 points.
const AUTO_SPACE: f64 = 14.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FirstSectionPage {
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) top: f64,
    pub(super) right: f64,
    pub(super) bottom: f64,
    pub(super) left: f64,
    pub(super) columns: usize,
    pub(super) has_page_field: bool,
}

impl FirstSectionPage {
    fn fits(&self) -> bool {
        let side = |value: f64| (72.0..=14_400.0).contains(&value);
        side(self.width)
            && side(self.height)
            && self.width - self.left - self.right >= 72.0
            && self.height - self.top - self.bottom >= 72.0
    }
}

pub(super) fn apply_source_page(
    options: &mut EmbeddedPdfOptions,
    rule: &mut PageRule,
    source: &SourceLayout,
    lookup: &dyn Fn(&str) -> Vec<String>,
) {
    let Some(page) = source.page.filter(FirstSectionPage::fits) else {
        return;
    };
    let set = |name: &str| !lookup(name).is_empty();
    let css_page = rule.size.is_some()
        || rule.margin_top.is_some()
        || rule.margin_right.is_some()
        || rule.margin_bottom.is_some()
        || rule.margin_left.is_some();
    if !set("papersize") && !set("geometry") && !set("margin") && !css_page {
        options.page_size = PageSize::Custom {
            width_pt: page.width,
            height_pt: page.height,
        };
        rule.margin_top = Some(page.top);
        rule.margin_right = Some(page.right);
        rule.margin_bottom = Some(page.bottom);
        rule.margin_left = Some(page.left);
    }
    if options.columns == 1 {
        options.columns = page.columns;
    }
    if !page.has_page_field && !set("pagestyle") {
        options.page_numbers = false;
    }
    if !set("fontsize")
        && let Some(size) = source
            .first_para_size
            .filter(|size| (4.0..=96.0).contains(size))
    {
        options.font_size_pt = size;
    }
    options.line_height = SINGLE_LINE;
}

/// Gives `settings` the source layout. With `word_defaults`, text is flush
/// left with no hyphens, as the defaults of `w:jc` and `w:autoHyphenation`
/// set it, and Word has no protrusion and no font expansion.
pub(super) fn use_source(settings: &mut Settings, source: SourceLayout, word_defaults: bool) {
    if word_defaults {
        settings.text_align = Align::Start;
        settings.hyphens = Hyphens::None;
        settings.protrusion = false;
        settings.expansion = false;
    }
    settings.source = source;
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum LineRule {
    Multiple(f64),
    AtLeast(f64),
    Exact(f64),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct BlockFormat {
    pub(super) before: f64,
    pub(super) after: f64,
    pub(super) start: f64,
    pub(super) end: f64,
    pub(super) first_line: f64,
    pub(super) align: Align,
    pub(super) line: LineRule,
    pub(super) size: f64,
    pub(super) color: Option<Rgb>,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) break_before: bool,
    pub(super) break_after: bool,
    pub(super) keep_next: bool,
}

impl BlockFormat {
    /// The size, the line height, the start and the width of the text of
    /// the block in a column at `x` that is `w` wide.
    pub(super) fn frame(&self, x: f64, w: f64) -> (f64, f64, f64, f64) {
        let start = self.start.min((w - MIN_INDENTED_WIDTH).max(0.0));
        let width = (w - start - self.end).max(MIN_INDENTED_WIDTH);
        (self.size, self.line_height(), x + start, width)
    }

    pub(super) fn line_height(&self) -> f64 {
        let single = self.size * SINGLE_LINE;
        match self.line {
            LineRule::Multiple(lines) => single * lines,
            LineRule::AtLeast(height) => single.max(height),
            LineRule::Exact(height) => height,
        }
    }
}

/// A border line of a Word table cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Edge {
    /// The width in points.
    pub(super) width: f64,
    pub(super) color: Rgb,
}

/// The fill and the borders of a Word table cell. The borders are at the
/// top, the end, the bottom and the start.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct SourceCell {
    pub(super) fill: Option<Rgb>,
    pub(super) edges: [Option<Edge>; 4],
}

/// A Word table, in the coordinates of its tree table.
#[derive(Debug)]
pub(super) struct SourceTable {
    /// The width of each grid column in points.
    grid: Vec<f64>,
    /// The cells of each row, in the order of `Slot::Cell`.
    cells: Vec<Vec<Option<SourceCell>>>,
    /// A cell has a border, so the table draws the borders of its cells.
    pub(super) borders: bool,
    /// A cell has a fill, so the table draws the fills of its cells.
    pub(super) fills: bool,
}

impl SourceTable {
    /// The table of the scene node `source` for the tree table `tree`, when
    /// the rows of both have the same number of cells.
    fn new(scene: &SceneDoc, source: NodeIx, tree: &Table) -> Option<Self> {
        let Some(Attach::Table { table }) = &scene.node(source).attach else {
            return None;
        };
        let table = scene.table(*table);
        let shape = scene.table_rows(source);
        if table_shape(tree) != shape {
            return None;
        }
        let edge = |border: Option<Border>| {
            border.map(|border| Edge {
                width: points(border.width).max(0.25),
                color: rgb(border.color).unwrap_or_default(),
            })
        };
        let cell = |row: usize, col: u32| {
            let word = scene.cell_source(source, PandocCell::new(row as u32, col))?;
            let format = &table.cells().get(word as usize)?.format;
            let b = format.borders;
            Some(SourceCell {
                fill: format.shading.and_then(|shading| rgb(shading.fill)),
                edges: [edge(b.top), edge(b.end), edge(b.bottom), edge(b.start)],
            })
        };
        let (mut cells, mut borders, mut fills) = (Vec::new(), false, false);
        for (row, &count) in shape.iter().enumerate() {
            let mut line = Vec::new();
            for col in 0..count {
                let cell = cell(row, col);
                if let Some(cell) = &cell {
                    borders |= cell.edges.iter().any(Option::is_some);
                    fills |= cell.fill.is_some();
                }
                line.push(cell);
            }
            cells.push(line);
        }
        Some(Self {
            grid: table.grid().iter().map(|width| points(*width)).collect(),
            cells,
            borders,
            fills,
        })
    }

    pub(super) fn cell(&self, row: usize, col: usize) -> Option<SourceCell> {
        *self.cells.get(row)?.get(col)?
    }

    /// The widths of the grid columns, made narrower to fit in `available`,
    /// when the grid has `columns` columns and gives each one a width.
    pub(super) fn widths(&self, columns: usize, available: f64) -> Option<Vec<f64>> {
        if self.grid.len() != columns || self.grid.iter().any(|width| *width <= 0.0) {
            return None;
        }
        let scale = (available / self.grid.iter().sum::<f64>()).min(1.0);
        Some(self.grid.iter().map(|width| width * scale).collect())
    }
}

/// The source of a block, or of the table of a `Block::Table`.
#[derive(Debug)]
enum Source {
    Block(BlockFormat),
    Table(SourceTable),
}

#[derive(Debug, Default)]
pub(super) struct SourceLayout {
    pub(super) page: Option<FirstSectionPage>,
    pub(super) first_para_size: Option<f64>,
    sources: HashMap<usize, Source>,
}

impl SourceLayout {
    pub(super) fn for_context(context: &Context, doc: &Pandoc, native: bool) -> Self {
        match context.scene.as_deref() {
            Some(scene) if native => {
                Self::new(scene, doc, context.conversion_limits().max_xml_memory)
            }
            _ => Self::default(),
        }
    }

    fn new(scene: &SceneDoc, doc: &Pandoc, max_bytes: u64) -> Self {
        let linked = link(scene, doc, max_bytes);
        let mut sources = HashMap::new();
        let mut section = None;
        let mut first_para_size = None;
        for (index, node) in linked.nodes().iter().enumerate() {
            let (NodeRef::Block(block), None) = (node.node, node.parent) else {
                continue;
            };
            let Some(placed) = u32::try_from(index)
                .ok()
                .and_then(|index| linked.placed(TreeIx::new(index)))
            else {
                continue;
            };
            let first = placed.at.sections.first;
            let starts_page = section.is_some_and(|before| before != first)
                && word_section(scene, first).is_some_and(|s| s.start != SectionStart::Continuous);
            section = Some(first);
            let source = placed.format.source();
            if let (Block::Table(tree), Some(source)) = (block, source) {
                if let Some(table) = SourceTable::new(scene, source, tree) {
                    sources.insert(address::<Table>(tree), Source::Table(table));
                }
                continue;
            }
            let para = source
                .and_then(|source| scene.node(source).attach.as_ref())
                .and_then(|attach| scene.attach_paras(attach).next())
                .map(|para| scene.para(para));
            let Some(para) = para else {
                continue;
            };
            let mut format = block_format(scene, para);
            format.break_before |= starts_page;
            if first_para_size.is_none() && matches!(block, Block::Para(_) | Block::Plain(_)) {
                first_para_size = Some(format.size);
            }
            sources.insert(address(block), Source::Block(format));
        }
        Self {
            page: page(scene),
            first_para_size,
            sources,
        }
    }

    pub(super) fn block(&self, block: &Block) -> Option<&BlockFormat> {
        match self.sources.get(&address(block))? {
            Source::Block(format) => Some(format),
            Source::Table(_) => None,
        }
    }

    pub(super) fn table(&self, table: &Table) -> Option<&SourceTable> {
        match self.sources.get(&address(table))? {
            Source::Table(table) => Some(table),
            Source::Block(_) => None,
        }
    }
}

fn address<T>(value: &T) -> usize {
    std::ptr::from_ref(value) as usize
}

fn word_section(scene: &SceneDoc, id: weavon_scene::SectionId) -> Option<&WordSection> {
    match &scene.section(id).kind {
        SectionKind::Word { section } => Some(section),
        _ => None,
    }
}

fn page(scene: &SceneDoc) -> Option<FirstSectionPage> {
    let section = word_section(scene, scene.first_section())?;
    let setup = &section.page;
    let size = setup.size();
    let margins = setup.margins();
    let columns = match &section.columns.columns {
        Columns::Equal { count, .. } => usize::from(count.get()),
        Columns::Custom { columns } => columns.get().len(),
        _ => 1,
    };
    let stories = [section.headers, section.footers];
    Some(FirstSectionPage {
        width: points(size.width.get()),
        height: points(size.height.get()),
        top: signed_points(margins.top).abs(),
        right: points(margins.right),
        bottom: signed_points(margins.bottom).abs(),
        left: points(margins.left) + points(margins.gutter),
        columns: columns.clamp(1, 2),
        has_page_field: stories
            .iter()
            .any(|set| stories_have_page_field(scene, set)),
    })
}

fn stories_have_page_field(scene: &SceneDoc, set: &HeaderSet) -> bool {
    let stories: [Option<StoryId>; 3] = [set.default, set.first, set.even];
    stories.into_iter().flatten().any(|story| {
        scene.story(story).items().iter().any(|item| match item {
            weavon_scene::Content::Para { para } => scene.para(*para).runs.iter().any(|run| {
                matches!(
                    run.kind,
                    RunKind::FieldBegin {
                        kind: FieldKind::Page,
                        ..
                    }
                )
            }),
            _ => false,
        })
    })
}

fn block_format(scene: &SceneDoc, para: &Paragraph) -> BlockFormat {
    let p = scene.para_format(para.format);
    let has_text =
        |run: &Run| matches!(&run.kind, RunKind::Text { text } if !text.trim().is_empty());
    let first_text = para.runs.iter().position(has_text);
    let last_text = para.runs.iter().rposition(has_text);
    let text_formats = || {
        para.runs
            .iter()
            .filter(|run| has_text(run))
            .map(|run| scene.run_format(run.format))
    };
    let first_text_format = text_formats()
        .next()
        .unwrap_or_else(|| scene.run_format(para.mark));
    let size = points(first_text_format.size.get()).clamp(1.0, MAX_SIZE);
    let page_break = |run: &Run| {
        matches!(
            run.kind,
            RunKind::Break {
                kind: BreakKind::Page
            }
        )
    };
    let break_before = para
        .runs
        .iter()
        .take(first_text.unwrap_or(usize::MAX))
        .any(page_break);
    let break_after = last_text.is_some_and(|at| para.runs.iter().skip(at + 1).any(page_break));
    BlockFormat {
        before: space(p.space_before, size),
        after: space(p.space_after, size),
        start: indent(p.start, size).max(0.0),
        end: indent(p.end, size).max(0.0),
        first_line: indent(p.first_line, size).max(0.0),
        align: align(p),
        line: line(p.line),
        size,
        color: rgb(first_text_format.color)
            .filter(|_| text_formats().all(|f| f.color == first_text_format.color)),
        bold: first_text_format.bold && text_formats().all(|f| f.bold),
        italic: first_text_format.italic && text_formats().all(|f| f.italic),
        break_before: p.page_break_before || break_before,
        break_after,
        keep_next: p.keep_next,
    }
}

fn points(length: Length) -> f64 {
    length.half_emu() as f64 / HALF_EMU_PER_POINT
}

fn signed_points(length: SignedLength) -> f64 {
    length.half_emu() as f64 / HALF_EMU_PER_POINT
}

fn space(space: Space, size: f64) -> f64 {
    match space {
        Space::Abs { length } => points(length),
        Space::Lines { lines } => f64::from(lines.get()) / 100.0 * size * SINGLE_LINE,
        Space::Auto => AUTO_SPACE,
        _ => 0.0,
    }
}

fn indent(indent: Indent, size: f64) -> f64 {
    match indent {
        Indent::Abs { length } => signed_points(length),
        Indent::Chars { chars } => f64::from(chars.get()) / 100.0 * size,
        _ => 0.0,
    }
}

fn line(line: LineSpacing) -> LineRule {
    match line {
        LineSpacing::Auto { lines } => LineRule::Multiple(f64::from(lines.get()) / 240.0),
        LineSpacing::AtLeast { length } => LineRule::AtLeast(points(length)),
        LineSpacing::Exact { length } => LineRule::Exact(points(length.get())),
        _ => LineRule::Multiple(1.0),
    }
}

fn align(format: &ParaFormat) -> Align {
    match format.align {
        SourceAlign::Center => Align::Center,
        SourceAlign::End => Align::End,
        SourceAlign::Both | SourceAlign::Distribute => Align::Justify,
        _ => Align::Start,
    }
}

fn rgb(color: ColorRef) -> Option<Rgb> {
    match color {
        ColorRef::Rgb { color } => Some([
            f64::from(color.r) / 255.0,
            f64::from(color.g) / 255.0,
            f64::from(color.b) / 255.0,
        ]),
        _ => None,
    }
}
