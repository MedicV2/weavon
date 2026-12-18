//! Rules 11 and 12: ghosts, drawings, the place of meta values, and the
//! draw order.

use std::collections::{HashMap, HashSet};
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::SortCold as _;
use weavon_ast::align::Budget;
use weavon_scene::tree::{MetaPath, NodeKind, NodeRef, Slot};
use weavon_scene::{
    Attach, Content, DrawingContent, DrawingId, DrawingPlacement, FloatAnchor, NoteId, ParaId,
    RunKind, SceneDoc, SectionId, StoryId, StoryKind, TableId,
};

use crate::{AnchorAt, Drawn, Gap, Ghost, Linked, MetaPlaced, Step, TreeIx, Walk};

struct Nearest {
    before: Vec<Option<(u32, u32)>>,
    after: Vec<Option<(u32, u32)>>,
}

impl Nearest {
    fn new(drawn: &[Option<u32>]) -> Self {
        let mut before = Vec::with_capacity(drawn.len());
        let mut last = None;
        for (i, d) in drawn.iter().enumerate() {
            if let Some(t) = d {
                last = Some((i as u32, *t));
            }
            before.push(last);
        }
        let mut after = vec![None; drawn.len()];
        let mut next = None;
        for (i, d) in drawn.iter().enumerate().rev() {
            if let Some(t) = d {
                next = Some((i as u32, *t));
            }
            *after.at_mut(i) = next;
        }
        Self { before, after }
    }

    fn gap(&self, i: u32, linked: &Linked<'_, '_>) -> Option<Gap> {
        let i = i as usize;
        let before = i
            .checked_sub(1)
            .and_then(|b| self.before.get(b).copied().flatten());
        if let Some((_, t)) = before {
            return Some(gap_at(linked, t, 1));
        }
        let after = self.after.get(i + 1).copied().flatten();
        after.map(|(_, t)| gap_at(linked, t, 0))
    }

    fn nearest(&self, i: u32) -> Option<u32> {
        let at = i as usize;
        let before = self.before.get(at).copied().flatten();
        let after = self.after.get(at).copied().flatten();
        match (before, after) {
            (Some((b, tb)), Some((a, ta))) => Some(if a - i < i - b { ta } else { tb }),
            (b, a) => b.or(a).map(|(_, t)| t),
        }
    }

    fn first(&self) -> Option<u32> {
        self.after.first().copied().flatten().map(|(_, t)| t)
    }
}

fn gap_at(linked: &Linked<'_, '_>, t: u32, offset: u32) -> Gap {
    let node = linked.nodes.at(t as usize);
    Gap {
        parent: node.parent.map(TreeIx),
        slot: node.slot,
        index: node.index + offset,
    }
}

fn attach_paras(scene: &SceneDoc, attach: &Attach, out: &mut Vec<ParaId>) {
    match attach {
        Attach::Drawing { drawing } => out.extend(scene.drawing_anchor(*drawing)),
        _ => out.extend(scene.attach_paras(attach)),
    }
}

pub(crate) fn finish(
    linked: &mut Linked<'_, '_>,
    cells: &HashMap<(TableId, u32), (u32, Slot)>,
    note_pairs: &[(u32, u32, u32, u32)],
    meta_start: u32,
    budget: &mut Budget<'_>,
) {
    let scene = linked.scene;
    let mirror = scene.mirror();
    let mut used_paras: HashSet<ParaId> = HashSet::new();
    let mut used_tables: HashSet<TableId> = HashSet::new();
    let mut paras = Vec::new();
    for node in mirror {
        match &node.attach {
            Some(Attach::Table { table }) => {
                used_tables.insert(*table);
            }
            Some(attach) => {
                paras.clear();
                attach_paras(scene, attach, &mut paras);
                used_paras.extend(paras.iter().copied());
            }
            None => {}
        }
    }
    let mut drawn_paras: HashMap<ParaId, u32> = HashMap::new();
    let mut drawn_tables: HashMap<TableId, u32> = HashMap::new();
    for t in 0..meta_start {
        let Some(s) = linked.placed.at(t as usize).format.source() else {
            continue;
        };
        match &mirror[s.index()].attach {
            Some(Attach::Table { table }) => {
                drawn_tables.entry(*table).or_insert(t);
            }
            Some(attach) => {
                paras.clear();
                attach_paras(scene, attach, &mut paras);
                for &para in &paras {
                    drawn_paras.entry(para).or_insert(t);
                }
            }
            None => {}
        }
    }
    budget.spend(mirror.len() + meta_start as usize);
    let mut notes: HashMap<NoteId, (u32, Slot)> = HashMap::new();
    for &(s, sn, t, tn) in note_pairs {
        if let Some(note) = nth_note(scene, s, sn) {
            notes.insert(note, (t, Slot::Note { note: tn }));
        }
    }
    let mut nearest: HashMap<StoryId, Nearest> = HashMap::new();
    let mut ghost_paras: HashSet<ParaId> = HashSet::new();
    for story in scene.story_ids() {
        let kind = scene.story(story).kind();
        if !matches!(
            kind,
            StoryKind::Body
                | StoryKind::TextBox { .. }
                | StoryKind::Cell { .. }
                | StoryKind::Note { .. }
        ) {
            continue;
        }
        let items = scene.story(story).items();
        budget.spend(2 * items.len() + 1);
        let drawn: Vec<Option<u32>> = items
            .iter()
            .map(|item| match *item {
                Content::Para { para } => drawn_paras.get(&para).copied(),
                Content::Table { table } => drawn_tables.get(&table).copied(),
                _ => None,
            })
            .collect();
        let near = Nearest::new(&drawn);
        let in_slot = |&(t, slot): &(u32, Slot)| Gap {
            parent: Some(TreeIx(t)),
            slot,
            index: 0,
        };
        let empty = match kind {
            StoryKind::Cell { table, cell } => cells.get(&(table, cell)).map(in_slot),
            StoryKind::Note { note } => notes.get(&note).map(in_slot),
            StoryKind::Body => Some(Gap {
                parent: None,
                slot: Slot::Top,
                index: 0,
            }),
            _ => None,
        };
        for (i, item) in items.iter().enumerate() {
            let used = match *item {
                Content::Para { para } => used_paras.contains(&para),
                Content::Table { table } => used_tables.contains(&table),
                _ => true,
            };
            if used {
                continue;
            }
            let at = near.gap(i as u32, linked).or(empty);
            if let Some(at) = at {
                if let Content::Para { para } = *item {
                    ghost_paras.insert(para);
                }
                linked.ghosts.push(Ghost { content: *item, at });
            }
        }
        nearest.insert(story, near);
    }
    let names: Vec<&str> = linked.doc.meta.0.keys().map(|k| k.as_str()).collect();
    for m in meta_start..linked.nodes.len() as u32 {
        let node = linked.nodes.at(m as usize);
        let (None, Slot::Meta { key }) = (node.parent, node.slot) else {
            continue;
        };
        let format = linked.placed.at(m as usize).format;
        let Some(s) = format.source() else { continue };
        let end = mirror.at(s.index()).end.index();
        let first = (s.index()..end).find_map(|i| match &mirror[i].attach {
            Some(Attach::Paras { pieces }) => Some(pieces.first().para),
            _ => None,
        });
        let after = first
            .and_then(|para| {
                let place = scene.para_place(para);
                nearest
                    .get(&place.story)
                    .and_then(|n| n.gap(place.index, linked))
            })
            .unwrap_or(Gap {
                parent: None,
                slot: Slot::Top,
                index: 0,
            });
        let Some(name) = names.get(key as usize) else {
            continue;
        };
        linked.meta.push(MetaPlaced {
            ix: TreeIx(m),
            path: MetaPath::key(*name),
            format,
            after,
        });
    }
    drawings(
        linked,
        &drawn_paras,
        &ghost_paras,
        &used_paras,
        &used_tables,
        &nearest,
        budget,
    );
}

fn nth_note(scene: &SceneDoc, s: u32, n: u32) -> Option<NoteId> {
    let Some(Attach::Paras { pieces }) = &scene.mirror().get(s as usize)?.attach else {
        return None;
    };
    pieces
        .get()
        .iter()
        .flat_map(|piece| {
            let runs = &scene.para(piece.para).runs;
            let range = piece.runs.start as usize..(piece.runs.end as usize).min(runs.len());
            runs.get(range).unwrap_or(&[]).iter()
        })
        .filter_map(|run| match run.kind {
            RunKind::NoteRef { note } => Some(note),
            _ => None,
        })
        .nth(n as usize)
}

fn drawings(
    linked: &mut Linked<'_, '_>,
    drawn_paras: &HashMap<ParaId, u32>,
    ghost_paras: &HashSet<ParaId>,
    used_paras: &HashSet<ParaId>,
    used_tables: &HashSet<TableId>,
    nearest: &HashMap<StoryId, Nearest>,
    budget: &mut Budget<'_>,
) {
    let scene = linked.scene;
    let mut prev_box: HashMap<DrawingId, DrawingId> = HashMap::new();
    let ids: Vec<DrawingId> = scene.drawing_ids().collect();
    for &id in &ids {
        if let Some(next) = scene.next_text_box(id) {
            prev_box.insert(next, id);
        }
    }
    let mut used_stories: HashSet<StoryId> = used_paras
        .iter()
        .map(|&p| scene.para_place(p).story)
        .collect();
    used_stories.extend(used_tables.iter().map(|&t| scene.table_place(t).0));
    budget.spend(2 * ids.len() + used_paras.len() + 1);
    let anchor_at = |para: ParaId| -> Option<AnchorAt> {
        if let Some(&ix) = drawn_paras.get(&para) {
            Some(AnchorAt::Block { ix: TreeIx(ix) })
        } else if ghost_paras.contains(&para) {
            Some(AnchorAt::Ghost { para })
        } else {
            None
        }
    };
    let mut out: Vec<(SectionId, u32, Drawn)> = Vec::new();
    for id in ids {
        let drawing = scene.drawing(id);
        let DrawingPlacement::Floating { floating } = &drawing.placement else {
            continue;
        };
        if matches!(
            scene.story(scene.drawing_owner(id)).kind(),
            StoryKind::Header | StoryKind::Footer
        ) {
            continue;
        }
        let z = floating.z.relative_height;
        if let FloatAnchor::Section { section } = floating.anchor {
            out.push((
                section,
                z,
                Drawn {
                    drawing: id,
                    anchor: AnchorAt::Section,
                },
            ));
            continue;
        }
        let Some(para) = scene.drawing_anchor(id) else {
            continue;
        };
        let anchor = match drawing.content {
            DrawingContent::TextBox { .. } => {
                let mut head = id;
                for _ in 0..=prev_box.len() {
                    match prev_box.get(&head) {
                        Some(&p) if p != id => head = p,
                        _ => break,
                    }
                }
                let story = scene.text_box_story(head);
                let content = story.and_then(|s| nearest.get(&s)).and_then(Nearest::first);
                match content {
                    Some(first) => Some(anchor_at(para).unwrap_or_else(|| {
                        let place = scene.para_place(para);
                        let near = nearest
                            .get(&place.story)
                            .and_then(|n| n.nearest(place.index));
                        AnchorAt::Block {
                            ix: TreeIx(near.unwrap_or(first)),
                        }
                    })),
                    None if !story.is_some_and(|s| used_stories.contains(&s)) => anchor_at(para),
                    None => None,
                }
            }
            _ => anchor_at(para),
        };
        let Some(anchor) = anchor else { continue };
        let section = match anchor {
            AnchorAt::Block { ix } => linked.placed.at(ix.0 as usize).at.sections.first,
            AnchorAt::Ghost { para } => scene.para_section(para).unwrap_or(scene.first_section()),
            AnchorAt::Section => scene.first_section(),
        };
        out.push((
            section,
            z,
            Drawn {
                drawing: id,
                anchor,
            },
        ));
    }
    out.sort_cold_by_key(|&(section, z, _)| (section, z));
    linked.drawn_sections = out.iter().map(|&(s, _, _)| s).collect();
    linked.drawn = out.into_iter().map(|(_, _, d)| d).collect();
}

enum Item {
    Ghost(usize),
    Meta(usize),
}

type GapKey = (Option<u32>, Slot);

pub(crate) fn walk<'a, 't>(linked: &'a Linked<'_, 't>) -> Walk<'a, 't> {
    let meta_start = linked
        .nodes
        .iter()
        .position(|n| n.parent.is_none() && n.kind() == NodeKind::Meta)
        .unwrap_or(linked.nodes.len()) as u32;
    let mut gaps: HashMap<GapKey, Vec<(u32, usize, Item)>> = HashMap::new();
    for (k, ghost) in linked.ghosts.iter().enumerate() {
        let key = (ghost.at.parent.map(|p| p.0), ghost.at.slot);
        gaps.entry(key)
            .or_default()
            .push((ghost.at.index, k, Item::Ghost(k)));
    }
    for (k, meta) in linked.meta.iter().enumerate() {
        let key = (meta.after.parent.map(|p| p.0), meta.after.slot);
        let seq = linked.ghosts.len() + k;
        gaps.entry(key)
            .or_default()
            .push((meta.after.index, seq, Item::Meta(k)));
    }
    for list in gaps.values_mut() {
        list.sort_cold_by_key(|&(index, seq, _)| (index, seq));
    }
    let mut group_end: HashMap<GapKey, u32> = HashMap::new();
    for node in &linked.nodes[..meta_start as usize] {
        let end = group_end.entry((node.parent, node.slot)).or_insert(0);
        *end = (*end).max(node.end);
    }
    let mut cursor: HashMap<GapKey, usize> = HashMap::new();
    let mut steps: Vec<Step<'a, 't>> = Vec::new();
    let mut open: Vec<(GapKey, u32)> = Vec::new();
    for i in 0..meta_start {
        while let Some(&(key, end)) = open.last() {
            if end > i {
                break;
            }
            flush(linked, &gaps, &mut cursor, key, None, &mut steps);
            open.pop();
        }
        let node = &linked.nodes[i as usize];
        let key = (node.parent, node.slot);
        if open.last().map(|(k, _)| *k) != Some(key) {
            open.push((key, group_end.get(&key).copied().unwrap_or(node.end)));
        }
        flush(
            linked,
            &gaps,
            &mut cursor,
            key,
            Some(node.index),
            &mut steps,
        );
        if let NodeRef::Block(block) = node.node {
            steps.push(Step::Block {
                ix: TreeIx(i),
                block,
                placed: &linked.placed[i as usize],
            });
        }
    }
    while let Some((key, _)) = open.pop() {
        flush(linked, &gaps, &mut cursor, key, None, &mut steps);
    }
    let mut rest: Vec<(usize, GapKey)> = gaps
        .iter()
        .filter_map(|(key, list)| {
            let at = cursor.get(key).copied().unwrap_or(0);
            list.get(at).map(|&(_, seq, _)| (seq, *key))
        })
        .collect();
    rest.sort_cold_by_key(|&(seq, _)| seq);
    for (_, key) in rest {
        flush(linked, &gaps, &mut cursor, key, None, &mut steps);
    }
    Walk {
        steps: steps.into_iter(),
    }
}

fn flush<'a, 't>(
    linked: &'a Linked<'_, 't>,
    gaps: &HashMap<GapKey, Vec<(u32, usize, Item)>>,
    cursor: &mut HashMap<GapKey, usize>,
    key: GapKey,
    limit: Option<u32>,
    steps: &mut Vec<Step<'a, 't>>,
) {
    let Some(list) = gaps.get(&key) else { return };
    let at = cursor.entry(key).or_insert(0);
    while let Some((index, _, item)) = list.get(*at) {
        if limit.is_some_and(|limit| *index > limit) {
            break;
        }
        *at += 1;
        emit(linked, item, steps);
    }
}

fn emit<'a, 't>(linked: &'a Linked<'_, 't>, item: &Item, steps: &mut Vec<Step<'a, 't>>) {
    match *item {
        Item::Ghost(k) => steps.push(Step::Ghost {
            ghost: &linked.ghosts[k],
        }),
        Item::Meta(k) => {
            let meta = &linked.meta[k];
            steps.push(Step::Meta { meta });
            let m = meta.ix.0 as usize;
            for i in m + 1..linked.nodes[m].end as usize {
                if let NodeRef::Block(block) = linked.nodes[i].node {
                    steps.push(Step::Block {
                        ix: TreeIx(i as u32),
                        block,
                        placed: &linked.placed[i],
                    });
                }
            }
        }
    }
}
