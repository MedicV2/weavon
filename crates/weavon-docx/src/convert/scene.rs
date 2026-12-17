mod list;
mod props;
mod table;

use weavon_scene::tree::{PandocCell, Slot, TreePath};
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
use super::*;

const MAX_DEPTH: usize = 64;

#[derive(Clone, Copy)]
struct SourcePara {
    para: ParaId,
    runs: u32,
}

/// The source of a body item of the reader.
enum SourceItem {
    Para(SourcePara),
    /// A table, and the scene cell of each Pandoc cell that has one.
    Table {
        table: TableId,
        cells: Vec<(PandocCell, u32)>,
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
        let Ok((table, _)) = self.b.table(body, table) else {
            self.failed = true;
            return None;
        };
        let cells = sources
            .iter()
            .filter_map(|&(cell, tc)| Some((cell, owners.get(tc as usize).copied().flatten()?)))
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
            match child.local() {
                "p" => {
                    let para = self.body_para(ns, child, rels, rels_part);
                    found.push(para);
                }
                "tbl" => found.push(None),
                "sdt" | "sdtContent" | "customXml" => {
                    self.nested_paras(ns, child, rels, rels_part, found, depth + 1);
                }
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
            self.story_paras(&ns, doc.root(), story, 0);
        }
    }

    fn story_paras(&mut self, ns: &DocxNs, parent: ElemRef<'_>, story: StoryId, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for child in parent.elements().filter(|c| ns.in_w(*c)) {
            match child.local() {
                "p" => {
                    self.para(ns, child, story);
                }
                "sdt" | "sdtContent" | "customXml" => {
                    self.story_paras(ns, child, story, depth + 1);
                }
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
        para_props.over(&style_para);
        let list = para_props
            .list(&direct)
            .and_then(|(num, level)| self.next_list_mark(num, level, &mut para_props));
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
        Some(ListMark::new(ListRef::new(list, at), text.into()))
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
            let mut def = LevelDef::new(level.pattern.as_str().into(), run, para);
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
            format.fonts.ascii = Some(self.b.font(FontFace::new(name.into()))?);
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
                        instruction: instruction.into(),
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
            let text = |text: &str| RunKind::Text { text: text.into() };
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
                            instruction: "".into(),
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
                        *instruction = joined.into();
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
                if let (SourceItem::Table { table, cells }, Block::Table(_)) = (item, block) {
                    self.attach_table(TreePath::top(index), *table, cells);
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

    fn attach_table(&mut self, path: TreePath, table: TableId, cells: &[(PandocCell, u32)]) {
        if self
            .b
            .attach(path.clone(), Attach::Table { table })
            .is_err()
        {
            self.failed = true;
            return;
        }
        for &(cell, word) in cells {
            self.failed |= self.b.attach_cell(path.clone(), cell, word).is_err();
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
    match name.to_ascii_uppercase().as_str() {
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
mod tests {
    use weavon_archive::zip::ArchiveWriter;
    use weavon_core::CompatMode;
    use weavon_scene::{
        Align, Color, ColorRef, Content, Indent, Orientation, RunKind, SectionKind, SignedLength,
        Space,
    };

    use super::*;

    const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

    fn two_section_docx() -> Vec<u8> {
        let root = format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="word/document.xml"/></Relationships>"#
        );
        let rels = format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/styles" Target="styles.xml"/><Relationship Id="rId2" Type="{REL}/footer" Target="footer1.xml"/><Relationship Id="rId3" Type="{REL}/theme" Target="theme/theme1.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:asciiTheme="minorHAnsi"/><w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="24"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Indented"><w:basedOn w:val="Normal"/><w:pPr><w:ind w:left="720"/></w:pPr><w:rPr><w:rFonts w:eastAsia="SimSun"/><w:color w:val="404040"/></w:rPr></w:style></w:styles>"#
        );
        let document = format!(
            r#"<w:document xmlns:w="{W}" xmlns:r="{R}"><w:body><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Title</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val="Indented"/><w:sectPr><w:footerReference w:type="default" r:id="rId2"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1417" w:right="1134" w:bottom="1134" w:left="1134" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr></w:pPr><w:r><w:t>Quoted</w:t></w:r></w:p><w:p><w:r><w:br w:type="page"/></w:r><w:r><w:rPr><w:rFonts w:ascii="Georgia" w:hAnsiTheme="majorHAnsi"/></w:rPr><w:t>Wide</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/></w:sectPr></w:body></w:document>"#
        );
        let footer = format!(
            r#"<w:ftr xmlns:w="{W}"><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:ftr>"#
        );
        let theme = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:fontScheme name="Office"><a:majorFont><a:latin typeface="Calibri Light"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#.to_owned();
        let mut zip = ArchiveWriter::new();
        for (name, data) in [
            ("_rels/.rels", root),
            ("word/theme/theme1.xml", theme),
            ("word/_rels/document.xml.rels", rels),
            ("word/document.xml", document),
            ("word/styles.xml", styles),
            ("word/footer1.xml", footer),
        ] {
            zip.write_deflated(name, data.as_bytes()).unwrap();
        }
        zip.finish().unwrap()
    }

    fn read(mode: CompatMode, capture: bool) -> (Pandoc, Option<Arc<SceneDoc>>) {
        let mut context = Context::pure();
        context.set_compat_mode(mode);
        context.set_capture_scene(capture);
        let doc = read_docx(&two_section_docx(), &ReaderOptions::default(), &mut context).unwrap();
        (doc, context.scene.take())
    }

    fn word(scene: &SceneDoc, index: usize) -> &weavon_scene::WordSection {
        match &scene.sections()[index].kind {
            SectionKind::Word { section } => section,
            _ => panic!("not a Word section"),
        }
    }

    fn source(scene: &SceneDoc, block: usize) -> ParaId {
        let node = scene.node(scene.node_ix(block).unwrap());
        scene
            .attach_paras(node.attach.as_ref().unwrap())
            .next()
            .unwrap()
    }

    #[test]
    fn a_page_writer_gets_the_sections_and_formats_of_the_source() {
        let (doc, scene) = read(CompatMode::Native, true);
        assert_eq!(doc.blocks.len(), 3);
        let scene = scene.unwrap();
        assert_eq!(scene.sections().len(), 2);
        let first = word(&scene, 0);
        assert_eq!(first.page.size().width.get(), Length::twips(11_906));
        assert_eq!(first.page.margins().top, SignedLength::twips(1417));
        assert_eq!(first.page.margins().left, Length::twips(1134));
        let footer = first.footers.default.unwrap();
        let page_field = scene.story(footer).items().iter().any(|item| match item {
            Content::Para { para } => scene.para(*para).runs.iter().any(|run| {
                matches!(
                    run.kind,
                    RunKind::FieldBegin {
                        kind: FieldKind::Page,
                        ..
                    }
                )
            }),
            _ => false,
        });
        assert!(page_field);
        let second = word(&scene, 1);
        assert_eq!(second.page.orientation(), Orientation::Landscape);
        assert_eq!(second.footers, first.footers, "the footer carries on");

        let title = scene.para(source(&scene, 0));
        let format = scene.para_format(title.format);
        assert_eq!(format.align, Align::Center);
        assert_eq!(
            format.space_after,
            Space::Abs {
                length: Length::twips(160)
            }
        );
        let run = scene.run_format(title.runs[0].format);
        assert_eq!(run.size.get(), Length::half_points(24));

        let quote = scene.para(source(&scene, 1));
        assert_eq!(
            scene.para_format(quote.format).start,
            Indent::Abs {
                length: SignedLength::twips(720)
            }
        );
        let color = scene.run_format(quote.runs[0].format).color;
        assert_eq!(
            color,
            ColorRef::Rgb {
                color: Color::rgb(0x40, 0x40, 0x40)
            }
        );

        let wide = source(&scene, 2);
        assert!(matches!(
            scene.para(wide).runs[0].kind,
            RunKind::Break {
                kind: BreakKind::Page
            }
        ));
        assert_eq!(scene.para_section(wide), scene.section_id(1));
    }

    #[test]
    fn a_run_gets_the_latin_font_of_its_theme_style_or_rfonts() {
        let (_, scene) = read(CompatMode::Native, true);
        let scene = scene.unwrap();
        let font = |block: usize, run: usize| {
            let para = scene.para(source(&scene, block));
            let ascii = scene.run_format(para.runs[run].format).fonts.ascii;
            scene.font(ascii.unwrap()).name.to_string()
        };
        assert_eq!(
            font(0, 0),
            "Calibri",
            "the minor theme font of the defaults"
        );
        assert_eq!(
            font(1, 0),
            "Calibri",
            "an rFonts with no Latin font keeps it"
        );
        assert_eq!(font(2, 1), "Georgia", "w:ascii comes before w:hAnsiTheme");
    }

    #[test]
    fn the_tree_does_not_change_with_the_layout_model() {
        let (with, _) = read(CompatMode::Native, true);
        let (without, none) = read(CompatMode::Native, false);
        assert_eq!(with, without);
        assert!(none.is_none());
        let (compat, scene) = read(CompatMode::Pandoc3_14, true);
        assert!(scene.is_none(), "compat mode makes no layout model");
        assert_eq!(compat.blocks.len(), 3);
    }

    fn word_docx(body: &str, styles: &str, numbering: &str) -> Vec<u8> {
        let rels = |parts: &[(&str, &str)]| {
            let rels: String = parts
                .iter()
                .map(|(kind, target)| {
                    format!(r#"<Relationship Id="{kind}" Type="{REL}/{kind}" Target="{target}"/>"#)
                })
                .collect();
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#
            )
        };
        let mut zip = ArchiveWriter::new();
        for (name, data) in [
            (
                "_rels/.rels",
                rels(&[("officeDocument", "word/document.xml")]),
            ),
            (
                "word/_rels/document.xml.rels",
                rels(&[("styles", "styles.xml"), ("numbering", "numbering.xml")]),
            ),
            (
                "word/document.xml",
                format!(
                    r#"<w:document xmlns:w="{W}"><w:body>{body}<w:sectPr/></w:body></w:document>"#
                ),
            ),
            (
                "word/styles.xml",
                format!(r#"<w:styles xmlns:w="{W}">{styles}</w:styles>"#),
            ),
            (
                "word/numbering.xml",
                format!(r#"<w:numbering xmlns:w="{W}">{numbering}</w:numbering>"#),
            ),
        ] {
            zip.write_deflated(name, data.as_bytes()).unwrap();
        }
        zip.finish().unwrap()
    }

    fn read_word(docx: &[u8]) -> (Pandoc, Arc<SceneDoc>) {
        let mut context = Context::pure();
        context.set_compat_mode(CompatMode::Native);
        context.set_capture_scene(true);
        let doc = read_docx(docx, &ReaderOptions::default(), &mut context).unwrap();
        (doc, context.scene.take().unwrap())
    }

    fn rgb(r: u8, g: u8, b: u8) -> ColorRef {
        ColorRef::Rgb {
            color: Color::rgb(r, g, b),
        }
    }

    #[test]
    fn a_paragraph_gets_its_borders_and_shading() {
        let line = |side: &str, color: &str| {
            format!(r#"<w:{side} w:val="single" w:sz="8" w:space="4" w:color="{color}"/>"#)
        };
        let styles = format!(
            r#"<w:style w:type="paragraph" w:styleId="Boxed"><w:pPr><w:pBdr>{}{}</w:pBdr><w:shd w:val="clear" w:color="auto" w:fill="FFFF00"/></w:pPr></w:style>"#,
            line("top", "00FF00"),
            line("left", "0000FF"),
        );
        let body = format!(
            r#"<w:p><w:pPr><w:pStyle w:val="Boxed"/><w:pBdr>{}<w:left w:val="nil"/>{}</w:pBdr></w:pPr><w:r><w:t>Boxed</w:t></w:r></w:p>"#,
            line("bottom", "FF0000"),
            line("right", "FF0000"),
        );
        let (_, scene) = read_word(&word_docx(&body, &styles, ""));
        let format = scene.para_format(scene.para(source(&scene, 0)).format);
        let line = |border: Option<weavon_scene::Border>| {
            border.map(|border| (border.width, border.space, border.color))
        };
        let red = Some((Length::eighth_points(8), Length::points(4), rgb(255, 0, 0)));
        let green = Some((Length::eighth_points(8), Length::points(4), rgb(0, 255, 0)));
        let borders = format.borders;
        assert_eq!(line(borders.top), green, "the top border of the style");
        assert_eq!(line(borders.bottom), red);
        assert_eq!(line(borders.end), red);
        assert_eq!(
            borders.start, None,
            "a nil side removes the side of the style"
        );
        let fill = format.shading.map(|shading| shading.fill);
        assert_eq!(fill, Some(rgb(255, 255, 0)));
    }

    #[test]
    fn a_list_paragraph_gets_its_label_and_the_indent_of_its_level() {
        let level = |ilvl: u8, format: &str, text: &str, extra: &str| {
            let left = 720 * (u32::from(ilvl) + 1);
            format!(
                r#"<w:lvl w:ilvl="{ilvl}"><w:start w:val="1"/><w:numFmt w:val="{format}"/><w:lvlText w:val="{text}"/>{extra}<w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
            )
        };
        let numbering = [
            r#"<w:abstractNum w:abstractNumId="1">"#.to_owned(),
            level(0, "decimal", "%1.", ""),
            level(1, "lowerRoman", "%1.%2)", r#"<w:suff w:val="space"/>"#),
            level(2, "upperLetter", "%3", ""),
            r#"</w:abstractNum><w:abstractNum w:abstractNumId="2">"#.to_owned(),
            level(
                0,
                "bullet",
                "\u{F0B7}",
                r#"<w:rPr><w:rFonts w:ascii="Symbol" w:hAnsi="Symbol"/></w:rPr>"#,
            ),
            level(1, "bullet", "o", ""),
            r#"</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num><w:num w:numId="3"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num>"#.to_owned(),
        ]
        .concat();
        let item = |num: u8, ilvl: u8, text: &str, ind: &str| {
            format!(
                r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{ilvl}"/><w:numId w:val="{num}"/></w:numPr>{ind}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
            )
        };
        let body = [
            item(1, 0, "One", ""),
            item(1, 1, "Inner", ""),
            item(1, 1, "Inner two", ""),
            item(1, 2, "Deep", ""),
            item(1, 0, "Two", r#"<w:ind w:left="1080"/>"#),
            item(1, 1, "Inner again", ""),
            item(2, 0, "Dot", ""),
            item(2, 1, "Circle", ""),
            item(3, 0, "Five", ""),
            item(0, 0, "Plain", ""),
        ]
        .concat();
        let (_, scene) = read_word(&word_docx(&body, "", &numbering));
        let paras: Vec<&Paragraph> = scene
            .story(scene.body())
            .items()
            .iter()
            .filter_map(|item| match item {
                Content::Para { para } => Some(scene.para(*para)),
                _ => None,
            })
            .collect();
        let labels: Vec<Option<&str>> = paras
            .iter()
            .map(|para| para.list.as_ref().map(|mark| &*mark.text))
            .collect();
        let expected = [
            "1.", "1.i)", "1.ii)", "A", "2.", "2.i)", "\u{2022}", "o", "5.",
        ];
        let expected: Vec<Option<&str>> = expected.into_iter().map(Some).chain([None]).collect();
        assert_eq!(labels, expected);
        let indents: Vec<(Indent, Indent)> = paras
            .iter()
            .map(|para| {
                let format = scene.para_format(para.format);
                (format.start, format.first_line)
            })
            .collect();
        let abs = |twips| Indent::Abs {
            length: SignedLength::twips(twips),
        };
        assert_eq!(indents[1], (abs(1440), abs(-360)), "the indent of level 1");
        assert_eq!(indents[4], (abs(1080), abs(-360)), "a direct indent wins");
        let mark = paras[1].list.as_ref().unwrap();
        let def = scene.list_def(scene.list(mark.list.list).def);
        let suffix = def.levels[usize::from(mark.list.level.get())].suffix;
        assert_eq!(suffix, weavon_scene::LabelSuffix::Space);
    }
}
