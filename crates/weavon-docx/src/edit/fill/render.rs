use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;

use weavon_archive::xml::{Splice, SpliceError, Splices, first_invalid_xml_char};
use weavon_core::revision::Sha256Digest;

use super::super::error::DocxEditError;
use super::super::index::{DocxParagraph, FreshParaIds, PackagePart};
use super::super::output::{Budget, PartOutput, Sink};
use super::super::publish::Origin;
use super::super::runs::{Cut, Cuts};
use super::super::scan::{NodeKind, scan_part};
use super::tags::{Tag, TagKind};
use super::template::{Item, PartTemplate, Section, Shape, TagAt, Unit};
use super::{DataProblem, MissingKeyPolicy, TemplateValue};

type Map = BTreeMap<String, TemplateValue>;

const MAX_STEPS: u64 = 1_000_000;

pub(super) struct Shared {
    budget: Budget,
    para_ids: FreshParaIds,
    steps_left: u64,
}

impl Shared {
    pub(super) fn new(budget: Budget, para_ids: FreshParaIds) -> Self {
        Shared {
            budget,
            para_ids,
            steps_left: MAX_STEPS,
        }
    }
}

enum Pass<'d> {
    Skip,
    Once,
    With(&'d Map),
    Each(&'d [Map]),
}

enum Action<'d> {
    Value(Cow<'d, str>),
    Keep,
    Remove,
    RemoveThrough { close: usize },
    InsideSpan,
}

struct NewParaIds<'a> {
    out: PartOutput<'a>,
    para_ids: &'a mut FreshParaIds,
    para_id_values: Vec<ParaIdValue>,
    path: &'a str,
}

struct ParaIdValue {
    range: Range<usize>,
    written: bool,
}

impl Sink for NewParaIds<'_> {
    fn copy(&mut self, range: Range<usize>) -> Result<(), DocxEditError> {
        let mut at = range.start;
        let first = self
            .para_id_values
            .partition_point(|value| value.range.start < range.start);
        for value in self.para_id_values.get_mut(first..).unwrap_or_default() {
            if value.range.end > range.end {
                break;
            }
            if !value.written {
                value.written = true;
                continue;
            }
            let id = self.para_ids.take(self.path)?;
            self.out.copy(at..value.range.start)?;
            self.out.push(format!("{id:08X}").as_bytes())?;
            at = value.range.end;
        }
        self.out.copy(at..range.end)
    }

    fn push(&mut self, bytes: &[u8]) -> Result<(), DocxEditError> {
        self.out.push(bytes)
    }

    fn check_fits(&self, len: usize) -> Result<(), DocxEditError> {
        self.out.check_fits(len)
    }
}

pub(super) fn render_part(
    part: &PackagePart,
    paragraphs: &[DocxParagraph],
    template: &PartTemplate,
    data: &Map,
    missing: MissingKeyPolicy,
    shared: &mut Shared,
) -> Result<(Vec<u8>, Vec<Origin>), DocxEditError> {
    let para_id_values = part
        .tree
        .paragraphs()
        .filter_map(|node| node.para_id_value.clone())
        .map(|range| ParaIdValue {
            range,
            written: false,
        })
        .collect();
    let mut renderer = Renderer {
        part,
        paragraphs,
        template,
        starts: part
            .tree
            .paragraphs()
            .map(|node| node.range.start)
            .collect(),
        missing,
        steps_left: &mut shared.steps_left,
        out: NewParaIds {
            out: shared.budget.part(&part.path, &part.bytes),
            para_ids: &mut shared.para_ids,
            para_id_values,
            path: &part.path,
        },
        origins: Vec::new(),
    };
    let mut scope = vec![data];
    renderer.items(&template.items, 0..part.bytes.len(), &mut scope)?;
    let Renderer { out, origins, .. } = renderer;
    repair(out.out.into_bytes(), origins, &part.path)
}

struct Renderer<'t, 'o> {
    part: &'t PackagePart,
    paragraphs: &'t [DocxParagraph],
    template: &'t PartTemplate,
    starts: Vec<usize>,
    missing: MissingKeyPolicy,
    steps_left: &'o mut u64,
    out: NewParaIds<'o>,
    origins: Vec<Origin>,
}

impl<'t> Renderer<'t, '_> {
    fn items<'d>(
        &mut self,
        items: &'t [Item],
        range: Range<usize>,
        scope: &mut Vec<&'d Map>,
    ) -> Result<(), DocxEditError> {
        let mut at = range.start;
        for item in items {
            match item {
                Item::Unit(unit) => {
                    let unit = self.unit_at(*unit)?;
                    self.copy(at..unit.range.start)?;
                    self.unit(unit, scope)?;
                    at = unit.range.end;
                }
                Item::Section { section, items } => {
                    let section = self.section_at(*section)?;
                    self.copy(at..section.extent.start)?;
                    match self.pass(scope, section, false)? {
                        Pass::Skip => {}
                        Pass::Once => self.body(items, section, scope, None)?,
                        Pass::With(map) => self.body(items, section, scope, Some(map))?,
                        Pass::Each(list) => {
                            for map in list {
                                self.body(items, section, scope, Some(map))?;
                            }
                        }
                    }
                    at = section.extent.end;
                }
            }
        }
        self.copy(at..range.end)
    }

    fn body<'d>(
        &mut self,
        items: &'t [Item],
        section: &Section,
        scope: &mut Vec<&'d Map>,
        map: Option<&'d Map>,
    ) -> Result<(), DocxEditError> {
        let steps = u64::try_from(items.len())
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        match self.steps_left.checked_sub(steps) {
            Some(left) => *self.steps_left = left,
            None => {
                let paragraph = self.paragraph_of(section.open)?;
                return Err(self.data_error(paragraph, &section.name, DataProblem::RepeatLimit));
            }
        }
        scope.extend(map);
        let rendered = self.items(items, section.body.clone(), scope);
        if map.is_some() {
            scope.pop();
        }
        rendered
    }

    fn copy(&mut self, range: Range<usize>) -> Result<(), DocxEditError> {
        self.out.copy(range.clone())?;
        let first = self.starts.partition_point(|&start| start < range.start);
        let end = self.starts.partition_point(|&start| start < range.end);
        let copied = self.paragraphs.get(first..end).unwrap_or_default();
        self.origins
            .extend(copied.iter().enumerate().map(|(at, paragraph)| Origin {
                source_paragraph: Some(first + at),
                text_sha256: paragraph.text_sha256,
            }));
        Ok(())
    }

    fn unit(&mut self, unit: &'t Unit, scope: &mut Vec<&Map>) -> Result<(), DocxEditError> {
        let actions = self.actions(unit, scope)?;
        let mut cuts: Vec<Cut<'_>> = Vec::with_capacity(actions.len());
        for (tag, action) in unit.tags.iter().zip(&actions) {
            let (range, insert) = match action {
                Action::Value(value) => (tag.own_range.clone(), value.as_ref()),
                Action::Remove => (tag.own_range.clone(), ""),
                Action::RemoveThrough { close } => {
                    let end = unit
                        .tags
                        .get(*close)
                        .map_or(tag.own_range.end, |close| close.own_range.end);
                    (tag.own_range.start..end, "")
                }
                Action::Keep | Action::InsideSpan => continue,
            };
            let cut = unit
                .runs
                .cut(tag.paragraph_index - unit.first_paragraph, range, insert)
                .ok_or_else(|| {
                    DocxEditError::verify(Some(&self.part.path), "a tag is not in one segment")
                })?;
            cuts.push(cut);
        }
        let cuts = Cuts::from(cuts);
        unit.runs.write(&self.part.bytes, &cuts, &mut self.out)?;
        let texts = unit.runs.edited_texts(&cuts);
        self.origins
            .extend(texts.iter().enumerate().map(|(at, text)| Origin {
                source_paragraph: Some(unit.first_paragraph + at),
                text_sha256: Sha256Digest::of(text.as_bytes()),
            }));
        Ok(())
    }

    fn actions<'d>(
        &self,
        unit: &Unit,
        scope: &mut Vec<&'d Map>,
    ) -> Result<Vec<Action<'d>>, DocxEditError> {
        let depth = scope.len();
        let mut actions = Vec::with_capacity(unit.tags.len());
        let mut pushed: Vec<bool> = Vec::new();
        let mut skip_to: Option<usize> = None;
        let mut inserted = 0usize;
        for (at, tag) in unit.tags.iter().enumerate() {
            if let Some(close) = skip_to {
                actions.push(Action::InsideSpan);
                if at >= close {
                    skip_to = None;
                }
                continue;
            }
            let inline = tag
                .section
                .and_then(|section| self.template.sections.get(section))
                .filter(|section| section.shape == Shape::Inline);
            let action = match (tag.kind, inline) {
                (TagKind::Variable, _) => {
                    let action = self.variable(scope, tag)?;
                    if let Action::Value(value) = &action {
                        inserted = inserted.saturating_add(value.len());
                        self.out.out.check_fits(inserted)?;
                        if first_invalid_xml_char(value).is_some() {
                            let problem = DataProblem::InvalidText;
                            return Err(self.data_error(tag.paragraph_index, &tag.name, problem));
                        }
                    }
                    action
                }
                (TagKind::Open { .. }, Some(section)) => match self.pass(scope, section, true)? {
                    Pass::Skip => {
                        skip_to = Some(section.close.tag);
                        Action::RemoveThrough {
                            close: section.close.tag,
                        }
                    }
                    Pass::Once => {
                        pushed.push(false);
                        Action::Remove
                    }
                    Pass::With(map) => {
                        scope.push(map);
                        pushed.push(true);
                        Action::Remove
                    }
                    Pass::Each(_) => {
                        let problem = DataProblem::InlineList;
                        return Err(self.data_error(tag.paragraph_index, &tag.name, problem));
                    }
                },
                (TagKind::Close, Some(_)) => {
                    if pushed.pop() == Some(true) {
                        scope.pop();
                    }
                    Action::Remove
                }
                (TagKind::Open { .. } | TagKind::Close, None) => Action::Remove,
            };
            actions.push(action);
        }
        scope.truncate(depth);
        Ok(actions)
    }

    fn pass<'d>(
        &self,
        scope: &[&'d Map],
        section: &Section,
        inline: bool,
    ) -> Result<Pass<'d>, DocxEditError> {
        let value = lookup(scope, &section.name);
        if value.is_none() && self.missing == MissingKeyPolicy::Error {
            let paragraph = self.paragraph_of(section.open)?;
            return Err(self.data_error(paragraph, &section.name, DataProblem::Missing));
        }
        let truthy = value.is_some_and(|value| match value {
            TemplateValue::Bool(value) => *value,
            TemplateValue::Text(text) => !text.is_empty(),
            TemplateValue::List(list) => !list.is_empty(),
            TemplateValue::Map(_) => true,
            TemplateValue::Null => false,
        });
        if section.inverted || !truthy {
            return Ok(if section.inverted != truthy {
                Pass::Once
            } else {
                Pass::Skip
            });
        }
        match value {
            Some(TemplateValue::Map(map)) => Ok(Pass::With(map)),
            Some(TemplateValue::List(_)) if inline => {
                let paragraph = self.paragraph_of(section.open)?;
                Err(self.data_error(paragraph, &section.name, DataProblem::InlineList))
            }
            Some(TemplateValue::List(list)) => Ok(Pass::Each(list)),
            _ => Ok(Pass::Once),
        }
    }

    fn variable<'d>(&self, scope: &[&'d Map], tag: &Tag) -> Result<Action<'d>, DocxEditError> {
        let text = match lookup(scope, &tag.name) {
            Some(TemplateValue::Text(text)) if text.contains('\r') => {
                Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
            }
            Some(TemplateValue::Text(text)) => Cow::Borrowed(text.as_str()),
            Some(TemplateValue::Bool(true)) => Cow::Borrowed("true"),
            Some(TemplateValue::Bool(false)) => Cow::Borrowed("false"),
            Some(TemplateValue::Null) => Cow::Borrowed(""),
            Some(TemplateValue::List(_) | TemplateValue::Map(_)) => {
                return Err(self.data_error(tag.paragraph_index, &tag.name, DataProblem::NotText));
            }
            None => match self.missing {
                MissingKeyPolicy::Error => {
                    return Err(self.data_error(
                        tag.paragraph_index,
                        &tag.name,
                        DataProblem::Missing,
                    ));
                }
                MissingKeyPolicy::Keep => return Ok(Action::Keep),
                MissingKeyPolicy::Empty => Cow::Borrowed(""),
            },
        };
        Ok(Action::Value(text))
    }

    fn data_error(&self, paragraph: usize, key: &str, problem: DataProblem) -> DocxEditError {
        match self.paragraphs.get(paragraph) {
            Some(paragraph) => DocxEditError::TemplateData {
                key: key.to_owned(),
                locator: paragraph.locator.clone(),
                problem,
            },
            None => DocxEditError::verify(Some(&self.part.path), "a tag is in no paragraph"),
        }
    }

    fn paragraph_of(&self, at: TagAt) -> Result<usize, DocxEditError> {
        self.unit_at(at.unit)?
            .tags
            .get(at.tag)
            .map(|tag| tag.paragraph_index)
            .ok_or_else(|| DocxEditError::verify(Some(&self.part.path), "a tag is missing"))
    }

    fn unit_at(&self, at: usize) -> Result<&'t Unit, DocxEditError> {
        self.template
            .units
            .get(at)
            .ok_or_else(|| DocxEditError::verify(Some(&self.part.path), "a unit is missing"))
    }

    fn section_at(&self, at: usize) -> Result<&'t Section, DocxEditError> {
        self.template
            .sections
            .get(at)
            .ok_or_else(|| DocxEditError::verify(Some(&self.part.path), "a section is missing"))
    }
}

fn lookup<'d>(scope: &[&'d Map], name: &str) -> Option<&'d TemplateValue> {
    let mut segments = name.split('.');
    let first = segments.next()?;
    let mut value = scope.iter().rev().find_map(|map| map.get(first))?;
    for segment in segments {
        match value {
            TemplateValue::Map(map) => value = map.get(segment)?,
            _ => return None,
        }
    }
    Some(value)
}

/// Makes the rendered part valid for Word. A table with no row goes away,
/// and a cell whose last block is not a paragraph gets an empty paragraph.
fn repair(
    bytes: Vec<u8>,
    origins: Vec<Origin>,
    path: &str,
) -> Result<(Vec<u8>, Vec<Origin>), DocxEditError> {
    let rescan = |bytes: &[u8]| {
        scan_part(bytes).map_err(|error| {
            DocxEditError::verify(
                Some(path),
                format!(
                    "the filled part is not valid at byte {} ({})",
                    error.offset, error.detail
                ),
            )
        })
    };
    let fail = |error: SpliceError| DocxEditError::verify(Some(path), error.to_string());
    let tree = rescan(&bytes)?;
    let mut has_row = vec![false; tree.nodes.len()];
    for node in &tree.nodes {
        if let (NodeKind::Row, Some(slot)) = (
            node.kind,
            node.enclosing_node.and_then(|p| has_row.get_mut(p)),
        ) {
            *slot = true;
        }
    }
    let mut splices = Splices::new(bytes.len());
    let mut removed_to = 0;
    for (node, _) in tree
        .nodes
        .iter()
        .zip(&has_row)
        .filter(|(node, has_row)| node.kind == NodeKind::Table && !**has_row)
    {
        if node.range.start >= removed_to {
            splices
                .push(Splice {
                    range: node.range.clone(),
                    bytes: Vec::new(),
                })
                .map_err(fail)?;
            removed_to = node.range.end;
        }
    }
    let (bytes, tree) = if splices.is_empty() {
        (bytes, tree)
    } else {
        let bytes = splices.apply(&bytes).map_err(fail)?;
        let tree = rescan(&bytes)?;
        (bytes, tree)
    };
    let mut last_block: Vec<Option<NodeKind>> = vec![None; tree.nodes.len()];
    for node in &tree.nodes {
        if matches!(node.kind, NodeKind::Paragraph | NodeKind::Table)
            && let Some(slot) = node
                .enclosing_node
                .and_then(|parent| last_block.get_mut(parent))
        {
            *slot = Some(node.kind);
        }
    }
    let mut inserts: Vec<(usize, Vec<u8>)> = Vec::new();
    for (node, last) in tree.nodes.iter().zip(&last_block) {
        let has_end_tag = node.content.end < node.range.end;
        if node.kind != NodeKind::Cell || *last == Some(NodeKind::Paragraph) || !has_end_tag {
            continue;
        }
        let name = bytes.get(node.name.clone()).unwrap_or_default();
        let prefix = name
            .iter()
            .position(|&byte| byte == b':')
            .and_then(|colon| name.get(..=colon))
            .unwrap_or_default();
        inserts.push((node.content.end, [b"<".as_slice(), prefix, b"p/>"].concat()));
    }
    if inserts.is_empty() {
        return Ok((bytes, origins));
    }
    inserts.sort_by_key(|(at, _)| *at);
    let starts: Vec<usize> = tree.paragraphs().map(|node| node.range.start).collect();
    let empty = Origin {
        source_paragraph: None,
        text_sha256: Sha256Digest::of(b""),
    };
    let mut merged = Vec::with_capacity(origins.len() + inserts.len());
    let mut kept = origins.into_iter();
    let mut splices = Splices::new(bytes.len());
    for (at, paragraph) in inserts {
        let before = starts.partition_point(|&start| start < at);
        while merged.len() < before + splices.len() {
            let origin = kept
                .next()
                .ok_or_else(|| DocxEditError::verify(Some(path), "a new paragraph has no place"))?;
            merged.push(origin);
        }
        merged.push(empty);
        splices
            .push(Splice {
                range: at..at,
                bytes: paragraph,
            })
            .map_err(fail)?;
    }
    merged.extend(kept);
    let bytes = splices.apply(&bytes).map_err(fail)?;
    Ok((bytes, merged))
}
