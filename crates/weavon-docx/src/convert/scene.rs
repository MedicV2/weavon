use weavon_core::shared::IntoText;
mod list;
mod props;
mod table;

use weavon_scene::tree::{PandocCell, Slot, TreePath, table_rows};
use weavon_scene::{
    Attach, BreakKind, DocSettings, Family, FieldKind, FontFace, HeaderSet, Length, LevelDef,
    ListDef, ListId, ListInstance, ListLevel, ListMark, ListRef, NonEmpty, ParaId, ParaPiece,
    Paragraph, Run, RunFormat, RunFormatId, RunKind, SceneBuilder, SceneDoc, SceneError, Section,
    SectionKind, StoryId, TableId, TrackChanges as SourceChanges,
};

use self::list::Lists;

use self::props::{
    HeaderKind, ParaProps, RunProps, SectionProps, StyleTable, ThemeFonts, on, twips,
};
use super::parts::RelsIndex;
use super::tables::collect_table_children;
use super::*;

const MAX_DEPTH: usize = 64;

#[derive(Clone, Copy)]
struct SourcePara {
    para: ParaId,
    runs: u32,
}

struct SourceCell {
    pandoc: PandocCell,
    word: u32,
    paras: Vec<SourcePara>,
}

/// The source of a body item of the reader.
enum SourceItem {
    Para(SourcePara),
    Table {
        table: TableId,
        cells: Vec<SourceCell>,
    },
}

pub(super) struct SceneFill {
    b: SceneBuilder,
    styles: StyleTable,
    theme: ThemeFonts,
    lists: Lists,
    items: Vec<Option<SourceItem>>,
    keeps_inserted_runs: bool,
    keeps_deleted_runs: bool,
    previous_headers: HeaderSet,
    previous_footers: HeaderSet,
    pending_story_parts: Vec<(String, StoryId)>,
    part_stories: HashMap<String, StoryId>,
    failed: bool,
}

impl SceneFill {
    /// Reads the styles and the settings of the main part. Only native
    /// mode fills the layout model, so the parts come from the
    /// relationships of the main part.
    pub(super) fn new(
        archive: &mut PartSource<'_>,
        rels_part: &str,
        doc_rels: &RelsIndex,
        limits: &XmlBudget,
        track_changes: TrackChanges,
        max_bytes: u64,
    ) -> Self {
        let mut part = |kind| {
            let path = main_child_part(rels_part, doc_rels, kind, true);
            load_optional_part(archive, path, limits).ok().flatten()
        };
        let styles = StyleTable::read(part("/styles").as_ref());
        let theme = ThemeFonts::read(part("/theme").as_ref());
        let lists = Lists::read(part("/numbering").as_ref());
        let settings = part("/settings");
        let mut fill = Self {
            b: SceneBuilder::new(
                Family::Docx,
                doc_settings(settings.as_ref(), track_changes),
                max_bytes,
            ),
            styles,
            theme,
            lists,
            items: Vec::new(),
            keeps_inserted_runs: track_changes != TrackChanges::RejectChanges,
            keeps_deleted_runs: track_changes != TrackChanges::AcceptChanges,
            previous_headers: HeaderSet::default(),
            previous_footers: HeaderSet::default(),
            pending_story_parts: Vec::new(),
            part_stories: HashMap::new(),
            failed: false,
        };
        let para = fill.styles.para.format();
        let run = fill.styles.run.clone();
        let defaults = fill.format(&run).and_then(|run| fill.b.defaults(para, run));
        fill.failed = defaults.is_err();
        fill
    }

    /// Reads the body child `child`, which gave the reader the items `added`.
    pub(super) fn body_child(
        &mut self,
        ns: &DocxNs,
        child: ElemRef<'_>,
        added: &[BodyItem],
        rels: &RelsIndex,
        rels_part: &str,
    ) {
        let start = self.items.len();
        if !self.failed {
            if ns.is_w(child, "sectPr") {
                self.end_section(ns, child, rels, rels_part);
            } else if ns.is_w(child, "p") {
                let para = self.body_para(ns, child, rels, rels_part);
                self.items.push(para.map(SourceItem::Para));
            } else if let [BodyItem::Table(_, _, sources)] = added
                && ns.is_w(child, "tbl")
            {
                let table = self.table(ns, child, sources);
                self.items.push(table);
            } else if ns.is_w(child, "sdt") || ns.is_w(child, "customXml") {
                let mut found = Vec::new();
                self.nested_paras(ns, child, rels, rels_part, &mut found, 0);
                if found.len() == added.len() {
                    self.items
                        .extend(found.into_iter().map(|p| p.map(SourceItem::Para)));
                }
            }
        }
        self.items.resize_with(start + added.len(), || None);
    }

    /// Adds the table `tbl` to the body. `sources` has the `w:tc` of each
    /// Pandoc cell.
    fn table(
        &mut self,
        ns: &DocxNs,
        tbl: ElemRef<'_>,
        sources: &[(PandocCell, u32)],
    ) -> Option<SourceItem> {
        let style = ns
            .w_child(tbl, "tblPr")
            .and_then(|pr| ns.w_child(pr, "tblStyle"))
            .and_then(|style| style.attr_w(ns.w_uri, "val"));
        let (table, owners) = table::read(ns, tbl, self.styles.table(style), style)?;
        let body = self.b.body();
        let Ok((table, stories)) = self.b.table(body, table) else {
            self.failed = true;
            return None;
        };
        let mut paras = vec![Vec::new(); stories.len()];
        let tcs = collect_table_children(tbl, ns, "tr")
            .into_iter()
            .flat_map(|tr| collect_table_children(tr, ns, "tc"));
        for (tc, owner) in tcs.zip(&owners) {
            let Some(at) = owner.map(|at| at as usize) else {
                continue;
            };
            if let (Some(&story), Some(found)) = (stories.get(at), paras.get_mut(at)) {
                self.story_paras(ns, tc, story, found, 0);
            }
        }
        let cells = sources
            .iter()
            .filter_map(|&(pandoc, tc)| {
                let word = owners.get(tc as usize).copied().flatten()?;
                let paras = std::mem::take(paras.get_mut(word as usize)?);
                Some(SourceCell {
                    pandoc,
                    word,
                    paras,
                })
            })
            .collect();
        Some(SourceItem::Table { table, cells })
    }

    fn nested_paras(
        &mut self,
        ns: &DocxNs,
        parent: ElemRef<'_>,
        rels: &RelsIndex,
        rels_part: &str,
        found: &mut Vec<Option<SourcePara>>,
        depth: usize,
    ) {
        if depth > MAX_DEPTH {
            return;
        }
        for child in parent.elements().filter(|c| ns.in_w(*c)) {
            weavon_ast::match_name! { child.local(),
                "p" => {
                    let para = self.body_para(ns, child, rels, rels_part);
                    found.push(para);
                },
                "tbl" => found.push(None),
                "sdt" | "sdtContent" | "customXml" => {
                    self.nested_paras(ns, child, rels, rels_part, found, depth + 1);
                },
                _ => {}
            }
        }
    }

    fn body_para(
        &mut self,
        ns: &DocxNs,
        p: ElemRef<'_>,
        rels: &RelsIndex,
        rels_part: &str,
    ) -> Option<SourcePara> {
        let body = self.b.body();
        let para = self.para(ns, p, body);
        let sect = ns
            .w_child(p, "pPr")
            .and_then(|ppr| ns.w_child(ppr, "sectPr"));
        if let Some(sect) = sect {
            self.end_section(ns, sect, rels, rels_part);
        }
        para
    }

    fn end_section(&mut self, ns: &DocxNs, sect: ElemRef<'_>, rels: &RelsIndex, rels_part: &str) {
        let props = SectionProps::read(ns, sect);
        let mut section = props.section;
        section.headers = self.stories(&props.headers, true, rels, rels_part);
        section.footers = self.stories(&props.footers, false, rels, rels_part);
        self.previous_headers = section.headers;
        self.previous_footers = section.footers;
        let section = Section::new(SectionKind::Word {
            section: Box::new(section),
        });
        if self.b.end_section(section).is_err() {
            self.failed = true;
        }
    }

    /// A kind with no reference keeps the story of the section before
    /// (ECMA-376 17.10.5).
    fn stories(
        &mut self,
        refs: &[(HeaderKind, String)],
        header: bool,
        rels: &RelsIndex,
        rels_part: &str,
    ) -> HeaderSet {
        let mut set = if header {
            self.previous_headers
        } else {
            self.previous_footers
        };
        for (kind, rid) in refs {
            let Some(path) = rels
                .get(rid)
                .filter(|rel| !rel.external)
                .and_then(|rel| resolve_target(rels_part, rel.target))
            else {
                continue;
            };
            let story = match self.part_stories.get(&path) {
                Some(story) => *story,
                None => {
                    let story = if header {
                        self.b.header()
                    } else {
                        self.b.footer()
                    };
                    let Ok(story) = story else {
                        self.failed = true;
                        return set;
                    };
                    self.part_stories.insert(path.clone(), story);
                    self.pending_story_parts.push((path, story));
                    story
                }
            };
            match kind {
                HeaderKind::Default => set.default = Some(story),
                HeaderKind::First => set.first = Some(story),
                HeaderKind::Even => set.even = Some(story),
            }
        }
        set
    }

    pub(super) fn fill_parts(&mut self, archive: &mut PartSource<'_>, limits: &XmlBudget) {
        for (path, story) in std::mem::take(&mut self.pending_story_parts) {
            if self.failed {
                return;
            }
            let Ok(Some(doc)) = load_optional_part(archive, Some(path), limits) else {
                continue;
            };
            let ns = DocxNs::from_doc(&doc);
            self.story_paras(&ns, doc.root(), story, &mut Vec::new(), 0);
        }
    }

    fn story_paras(
        &mut self,
        ns: &DocxNs,
        parent: ElemRef<'_>,
        story: StoryId,
        found: &mut Vec<SourcePara>,
        depth: usize,
    ) {
        if depth > MAX_DEPTH {
            return;
        }
        for child in parent.elements().filter(|c| ns.in_w(*c)) {
            weavon_ast::match_name! { child.local(),
                "p" => found.extend(self.para(ns, child, story)),
                "sdt" | "sdtContent" | "customXml" => {
                    self.story_paras(ns, child, story, found, depth + 1);
                },
                _ => {}
            }
        }
    }

    fn para(&mut self, ns: &DocxNs, p: ElemRef<'_>, story: StoryId) -> Option<SourcePara> {
        if self.failed {
            return None;
        }
        let ppr = ns.w_child(p, "pPr");
        let pstyle = ppr
            .and_then(|ppr| ns.w_child(ppr, "pStyle"))
            .and_then(|style| style.attr_w(ns.w_uri, "val"));
        let style = self.styles.para_style(pstyle).map(str::to_owned);
        let (style_para, style_run) = style.map(|id| self.styles.resolve(&id)).unwrap_or_default();
        let direct = ppr.map(|ppr| ParaProps::read(ns, ppr)).unwrap_or_default();
        let mut para_props = self.styles.para.clone();
        let mut level = ParaProps::default();
        let list = style_para
            .list(&direct)
            .and_then(|(num, at)| self.next_list_mark(num, at, &mut level));
        let (first, second) = if direct.numbered() {
            (&style_para, &level)
        } else {
            (&level, &style_para)
        };
        para_props.over(first);
        para_props.over(second);
        para_props.over(&direct);
        let mut base = self.styles.run.clone();
        base.over(&style_run);
        let mut mark = base.clone();
        if let Some(rpr) = ppr.and_then(|ppr| ns.w_child(ppr, "rPr")) {
            mark.over(&RunProps::read(ns, rpr));
        }
        let format = self.b.para_format(para_props.format());
        let mark = self.run_format(&mark);
        let (Ok(format), Some(mark)) = (format, mark) else {
            self.failed = true;
            return None;
        };
        let mut runs = Vec::new();
        let mut fields = Vec::new();
        self.inlines(ns, p, &base, &mut runs, &mut fields, 0);
        let count = u32::try_from(runs.len()).ok()?;
        let mut para = Paragraph::new(format, mark);
        para.runs = runs;
        para.list = list;
        match self.b.para(story, para) {
            Ok(para) => Some(SourcePara { para, runs: count }),
            Err(_) => {
                self.failed = true;
                None
            }
        }
    }

    /// Counts the next paragraph of the list `num` at `level`, gives `props`
    /// the properties of the level, and returns the label of the paragraph.
    #[inline(never)]
    fn next_list_mark(&mut self, num: u32, level: u8, props: &mut ParaProps) -> Option<ListMark> {
        let num = self.lists.num(num)?;
        let list = self.list_id(num)?;
        let at = ListLevel::new(level)?;
        let text = self
            .lists
            .next_label(num, usize::from(level), &self.theme)?;
        let def = self.lists.defs.get(self.lists.nums.get(num)?.def)?;
        props.over(&def.levels.get(usize::from(level))?.para);
        Some(ListMark::new(ListRef::new(list, at), text.into_text()))
    }

    /// The scene list of the list `num`. The first call adds its definition.
    #[inline(never)]
    fn list_id(&mut self, num: usize) -> Option<ListId> {
        let entry = self.lists.nums.get(num)?;
        if let Some(id) = entry.list {
            return id;
        }
        let (def, starts) = (entry.def, entry.starts);
        let levels = std::mem::take(&mut self.lists.defs.get_mut(def)?.levels);
        let mut defs = Vec::with_capacity(levels.len());
        for level in &levels {
            let para = self.b.para_format(level.para.format());
            let (Ok(para), Some(run)) = (para, self.run_format(&level.run)) else {
                break;
            };
            let mut def = LevelDef::new(level.pattern.as_str().into_text(), run, para);
            (def.start, def.number_format) = (level.start, level.format.clone());
            def.suffix = level.suffix;
            defs.push(def);
        }
        if let Some(def) = self.lists.defs.get_mut(def) {
            def.levels = levels;
        }
        let id = defs.try_into().ok().and_then(|levels| {
            let def = self.b.list_def(ListDef::new(levels)).ok()?;
            let mut list = ListInstance::new(def);
            list.start_overrides = starts;
            self.b.list(list).ok()
        });
        self.failed |= id.is_none();
        if let Some(entry) = self.lists.nums.get_mut(num) {
            entry.list = Some(id);
        }
        id
    }

    fn format(&mut self, props: &RunProps) -> std::result::Result<RunFormat, SceneError> {
        let mut format = props.format();
        if let Some(name) = props.latin_font(&self.theme) {
            format.fonts.ascii = Some(self.b.font(FontFace::new(name.into_text()))?);
        }
        Ok(format)
    }

    fn run_format(&mut self, props: &RunProps) -> Option<RunFormatId> {
        let id = self
            .format(props)
            .and_then(|format| self.b.run_format(format));
        self.failed |= id.is_err();
        id.ok()
    }

    fn inlines(
        &mut self,
        ns: &DocxNs,
        parent: ElemRef<'_>,
        base: &RunProps,
        runs: &mut Vec<Run>,
        fields: &mut Vec<usize>,
        depth: usize,
    ) {
        if depth > MAX_DEPTH || self.failed {
            return;
        }
        for child in parent.elements().filter(|c| ns.in_w(*c)) {
            match child.local() {
                "r" => self.run(ns, child, base, runs, fields),
                "hyperlink" | "smartTag" | "customXml" | "sdt" | "sdtContent" | "dir" | "bdo" => {
                    self.inlines(ns, child, base, runs, fields, depth + 1);
                }
                "ins" | "moveTo" if self.keeps_inserted_runs => {
                    self.inlines(ns, child, base, runs, fields, depth + 1);
                }
                "del" | "moveFrom" if self.keeps_deleted_runs => {
                    self.inlines(ns, child, base, runs, fields, depth + 1);
                }
                "fldSimple" => {
                    let Some(format) = self.run_format(base) else {
                        return;
                    };
                    let instruction = child.attr_w(ns.w_uri, "instr").unwrap_or_default();
                    let kind = field_kind(instruction);
                    let begin = RunKind::FieldBegin {
                        instruction: instruction.into_text(),
                        kind,
                    };
                    runs.push(Run::new(begin, format));
                    runs.push(Run::new(RunKind::FieldSeparate, format));
                    self.inlines(ns, child, base, runs, fields, depth + 1);
                    runs.push(Run::new(RunKind::FieldEnd, format));
                }
                _ => {}
            }
        }
    }

    fn run(
        &mut self,
        ns: &DocxNs,
        r: ElemRef<'_>,
        base: &RunProps,
        runs: &mut Vec<Run>,
        fields: &mut Vec<usize>,
    ) {
        let mut props = base.clone();
        if let Some(rpr) = ns.w_child(r, "rPr") {
            let char_style = ns
                .w_child(rpr, "rStyle")
                .and_then(|style| style.attr_w(ns.w_uri, "val"));
            if let Some(id) = char_style {
                props.over(&self.styles.resolve(id).1);
            }
            props.over(&RunProps::read(ns, rpr));
        }
        let Some(format) = self.run_format(&props) else {
            return;
        };
        for child in r.elements().filter(|c| ns.in_w(*c)) {
            let text = |text: &str| RunKind::Text {
                text: text.into_text(),
            };
            let kind = match child.local() {
                "t" => text(&child.text_cow()),
                "delText" if self.keeps_deleted_runs => text(&child.text_cow()),
                "noBreakHyphen" => text("\u{2011}"),
                "softHyphen" => text("\u{AD}"),
                "tab" => RunKind::Tab,
                "cr" => RunKind::Break {
                    kind: BreakKind::Line,
                },
                "br" => RunKind::Break {
                    kind: match child.attr_w(ns.w_uri, "type") {
                        Some("page") => BreakKind::Page,
                        Some("column") => BreakKind::Column,
                        _ => BreakKind::Line,
                    },
                },
                "fldChar" => match child.attr_w(ns.w_uri, "fldCharType") {
                    Some("begin") => {
                        fields.push(runs.len());
                        RunKind::FieldBegin {
                            instruction: "".into_text(),
                            kind: FieldKind::Other,
                        }
                    }
                    Some("separate") => RunKind::FieldSeparate,
                    Some("end") => {
                        fields.pop();
                        RunKind::FieldEnd
                    }
                    _ => continue,
                },
                "instrText" => {
                    if let Some(at) = fields.last().copied()
                        && let Some(Run {
                            kind: RunKind::FieldBegin { instruction, kind },
                            ..
                        }) = runs.get_mut(at)
                    {
                        let mut joined = instruction.to_string();
                        joined.push_str(&child.text_cow());
                        *kind = field_kind(&joined);
                        *instruction = joined.into_text();
                    }
                    continue;
                }
                _ => continue,
            };
            runs.push(Run::new(kind, format));
        }
    }

    pub(super) fn finish(
        mut self,
        doc: &Pandoc,
        origins: &[Option<Range<usize>>],
    ) -> Option<SceneDoc> {
        let items = std::mem::take(&mut self.items);
        for (index, (block, origin)) in doc.blocks.iter().zip(origins).enumerate() {
            let (Some(range), Ok(index)) = (origin, u32::try_from(index)) else {
                continue;
            };
            let items = items.get(range.clone()).unwrap_or_default();
            for item in items.iter().flatten() {
                if let (SourceItem::Table { table, cells }, Block::Table(tree)) = (item, block) {
                    self.attach_table(TreePath::top(index), *table, cells, tree);
                }
            }
            let paras: Vec<SourcePara> = items
                .iter()
                .filter_map(|item| match item {
                    Some(SourceItem::Para(para)) => Some(*para),
                    _ => None,
                })
                .collect();
            if paras.is_empty() {
                continue;
            }
            let mut leaves = Vec::new();
            leaf_paths(block, TreePath::top(index), &mut leaves, 0);
            if leaves.len() == paras.len() {
                for (path, para) in leaves.into_iter().zip(paras) {
                    self.attach(path, &[para]);
                }
            } else if let [path] = leaves.as_slice() {
                self.attach(path.clone(), &paras);
            }
        }
        if self.failed {
            return None;
        }
        Some(self.b.finish(doc).scene)
    }

    fn attach_table(&mut self, path: TreePath, table: TableId, cells: &[SourceCell], tree: &Table) {
        if self
            .b
            .attach(path.clone(), Attach::Table { table })
            .is_err()
        {
            self.failed = true;
            return;
        }
        for cell in cells {
            let PandocCell { row, col, .. } = cell.pandoc;
            self.failed |= self
                .b
                .attach_cell(path.clone(), cell.pandoc, cell.word)
                .is_err();
            let content = table_rows(tree)
                .nth(row as usize)
                .and_then(|tree_row| tree_row.cells.get(col as usize));
            let Some(content) = content else {
                continue;
            };
            let slot = Slot::Cell { row, col };
            let mut leaves = Vec::new();
            for (index, block) in (0..).zip(&content.content) {
                leaf_paths(block, path.clone().child(slot, index), &mut leaves, 0);
            }
            let all = cell.paras.as_slice();
            let with_runs: Vec<SourcePara> = all.iter().filter(|p| p.runs > 0).copied().collect();
            let paras = [all, &with_runs]
                .into_iter()
                .find(|paras| paras.len() == leaves.len());
            for (leaf, para) in leaves.into_iter().zip(paras.unwrap_or_default()) {
                self.attach(leaf, &[*para]);
            }
        }
    }

    fn attach(&mut self, path: TreePath, paras: &[SourcePara]) {
        let pieces = paras
            .iter()
            .map(|source| ParaPiece::new(source.para, 0..source.runs))
            .collect();
        if let Some(pieces) = NonEmpty::new(pieces)
            && self.b.attach(path, Attach::Paras { pieces }).is_err()
        {
            self.failed = true;
        }
    }
}

fn leaf_paths(block: &Block, path: TreePath, out: &mut Vec<TreePath>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    let children = |blocks: &[Block], slot: Slot, out: &mut Vec<TreePath>| {
        for (index, child) in blocks.iter().enumerate() {
            if let Ok(index) = u32::try_from(index) {
                leaf_paths(child, path.clone().child(slot, index), out, depth + 1);
            }
        }
    };
    let items: &[Vec<Block>] = match block {
        Block::Para(_)
        | Block::Plain(_)
        | Block::Header(_)
        | Block::CodeBlock(_)
        | Block::LineBlock(_)
        | Block::RawBlock(_)
        | Block::HorizontalRule => return out.push(path.clone()),
        Block::BlockQuote(blocks) => return children(blocks, Slot::Blocks, out),
        Block::Div(div) => return children(&div.1, Slot::Blocks, out),
        Block::BulletList(items) => items,
        Block::OrderedList(list) => &list.1,
        _ => return,
    };
    for (item, blocks) in items.iter().enumerate() {
        if let Ok(item) = u32::try_from(item) {
            children(blocks, Slot::Item { item }, out);
        }
    }
}

fn field_kind(instruction: &str) -> FieldKind {
    let name = instruction.split_whitespace().next().unwrap_or_default();
    weavon_ast::match_name! { name.to_ascii_uppercase().as_str(),
        "PAGE" => FieldKind::Page,
        "NUMPAGES" => FieldKind::NumPages,
        "SECTIONPAGES" => FieldKind::SectionPages,
        "TOC" => FieldKind::Toc,
        "REF" | "PAGEREF" | "NOTEREF" => FieldKind::Ref,
        "HYPERLINK" => FieldKind::Hyperlink,
        _ => FieldKind::Other,
    }
}

fn doc_settings(settings: Option<&CompactDoc>, track_changes: TrackChanges) -> DocSettings {
    let mut out = DocSettings::default();
    out.track_changes = match track_changes {
        TrackChanges::AcceptChanges => SourceChanges::Accept,
        TrackChanges::RejectChanges => SourceChanges::Reject,
        TrackChanges::AllChanges => SourceChanges::All,
    };
    out.default_tab = Length::twips(720);
    let Some(doc) = settings else {
        return out;
    };
    let ns = DocxNs::from_doc(doc);
    let root = doc.root();
    let flag = |name: &str| ns.w_child(root, name).is_some_and(|el| on(&ns, el));
    out.even_and_odd_headers = flag("evenAndOddHeaders");
    out.mirror_margins = flag("mirrorMargins");
    let tab = ns
        .w_child(root, "defaultTabStop")
        .and_then(|el| el.attr_w(ns.w_uri, "val"))
        .and_then(twips)
        .and_then(|n| u32::try_from(n).ok());
    if let Some(tab) = tab {
        out.default_tab = Length::twips(tab);
    }
    out
}

#[cfg(test)]
mod tests;
