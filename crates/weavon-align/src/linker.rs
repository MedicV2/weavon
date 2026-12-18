//! The driver of the link: the sequences of rules 2 to 8, the containers of
//! rule 10 and the meta values of rule 12, on an explicit work list.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::align::Budget;
use weavon_ast::{Block, Pandoc};
use weavon_scene::tokens::{LeafTokens, node_tokens};
use weavon_scene::tree::{self, NodeKind, NodeRef, Slot, TreeNode};
use weavon_scene::{Attach, BlockKey, NodeIx, Role, SceneDoc, StoryId, StoryKind, TableId};

use crate::inline::link_leaf;
use crate::seq::{Alignment, align};
use crate::similar::{Bag, How, Rarity, Side, Units};
use crate::{At, Class, Format, LinkWarning, Linked, Placed, SectionSpan, StoryRef, StorySpan};

mod table;

pub(crate) fn run<'s, 't>(scene: &'s SceneDoc, doc: &'t Pandoc, max_bytes: u64) -> Linked<'s, 't> {
    let mut check = || true;
    let budget = Budget::new(usize::try_from(max_bytes).unwrap_or(usize::MAX), &mut check);
    let nodes = tree::nodes(doc);
    let mut linker = Linker::new(scene, nodes, budget);
    linker.link_all(doc);
    linker.finish(doc)
}

#[derive(Debug, Clone, Copy, Default)]
struct SrcAt {
    sections: Option<SectionSpan>,
    story: Option<StorySpan>,
}

impl SrcAt {
    fn merge(self, other: Self) -> Self {
        let sections = match (self.sections, other.sections) {
            (Some(a), Some(b)) => Some(SectionSpan {
                first: a.first.min(b.first),
                last: a.last.max(b.last),
            }),
            (a, b) => a.or(b),
        };
        let story = match (self.story, other.story) {
            (Some(a), Some(b)) if a == b => Some(a),
            (Some(_), Some(_)) => Some(StorySpan::Mixed),
            (a, b) => a.or(b),
        };
        Self { sections, story }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Ctx {
    at: At,
    class: Class,
}

enum Job {
    Blocks {
        src: Vec<u32>,
        tree: Vec<u32>,
        ctx: Ctx,
    },
    Children {
        src: Option<u32>,
        tree: u32,
        ctx: Ctx,
    },
}

/// A unit of a sequence of rule 10 (a list item, a note, a table row or
/// column, a definition): its key and its nodes.
struct UnitSet {
    key: u64,
    members: Vec<u32>,
}

type Groups = Vec<(Slot, Vec<u32>)>;

pub(crate) struct Linker<'s, 't, 'c> {
    scene: &'s SceneDoc,
    nodes: Vec<TreeNode<'t>>,
    tree_keys: Vec<u64>,
    src_keys: Vec<u64>,
    src_ix: Vec<NodeIx>,
    tokens: Vec<Option<LeafTokens>>,
    tree_bags: Vec<Option<Bag>>,
    src_bags: Vec<Option<Bag>>,
    rarity: Rarity,
    src_at: Vec<SrcAt>,
    by_class: HashMap<(Class, u64), Vec<u32>>,
    placed: Vec<Option<Placed>>,
    inline: Vec<Option<crate::InlineLink>>,
    pub(crate) cells: HashMap<(TableId, u32), (u32, Slot)>,
    pub(crate) note_pairs: Vec<(u32, u32, u32, u32)>,
    jobs: Vec<Job>,
    budget: Budget<'c>,
    stopped: bool,
    meta_start: u32,
}

fn key64(key: BlockKey) -> u64 {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

fn combine(keys: impl IntoIterator<Item = u64>) -> u64 {
    let mut hasher = DefaultHasher::new();
    for key in keys {
        key.hash(&mut hasher);
    }
    hasher.finish()
}

fn story_ref(scene: &SceneDoc, mut story: StoryId) -> Option<StoryRef> {
    for _ in 0..=scene.mirror().len() + 1 {
        match scene.story(story).kind() {
            StoryKind::Body => return Some(StoryRef::Body),
            StoryKind::TextBox { drawing } => return Some(StoryRef::TextBox { drawing }),
            StoryKind::Cell { table, .. } => story = scene.table_place(table).0,
            _ => return None,
        }
    }
    None
}

fn own_at(scene: &SceneDoc, attach: &Attach) -> (SrcAt, Option<Class>) {
    let one = |story: StoryId, sections: Option<SectionSpan>| {
        let at = SrcAt {
            sections,
            story: story_ref(scene, story).map(|story| StorySpan::One { story }),
        };
        (at, Some(Class::of(scene.story(story).kind())))
    };
    match attach {
        Attach::Paras { pieces } => {
            let mut at = SrcAt::default();
            for piece in pieces.get() {
                let place = scene.para_place(piece.para);
                let sections = scene.para_section(piece.para).map(SectionSpan::one);
                at = at.merge(one(place.story, sections).0);
            }
            let first = scene.para_place(pieces.first().para).story;
            (at, Some(Class::of(scene.story(first).kind())))
        }
        Attach::Table { table } => one(scene.table_place(*table).0, None),
        Attach::Drawing { drawing } => {
            let sections = scene
                .drawing_anchor(*drawing)
                .and_then(|para| scene.para_section(para))
                .map(SectionSpan::one);
            one(scene.drawing_owner(*drawing), sections)
        }
        _ => (SrcAt::default(), None),
    }
}

impl<'s, 't, 'c> Linker<'s, 't, 'c> {
    fn new(scene: &'s SceneDoc, nodes: Vec<TreeNode<'t>>, mut budget: Budget<'c>) -> Self {
        let mirror = scene.mirror();
        let tokens: Vec<Option<LeafTokens>> = nodes
            .iter()
            .map(|node| {
                if node.is_leaf() {
                    node_tokens(node)
                } else {
                    None
                }
            })
            .collect();
        let token_bytes: usize = tokens.iter().flatten().map(LeafTokens::bytes).sum();
        budget.spend(
            nodes.len() * (size_of::<TreeNode<'_>>() + size_of::<Placed>() + 96)
                + mirror.len() * 96
                + token_bytes,
        );
        let tree_bags = tokens
            .iter()
            .map(|t| t.as_ref().map(|t| Bag::of_text(t.text(), &mut budget)))
            .collect();
        let src_bags: Vec<Option<Bag>> = (0..mirror.len())
            .map(|i| {
                scene
                    .node_ix(i)
                    .and_then(|ix| scene.leaf(ix))
                    .map(|leaf| Bag::of_text(leaf.tokens().text(), &mut budget))
            })
            .collect();
        let rarity = Rarity::new(src_bags.iter().flatten());
        let mut src_at = vec![SrcAt::default(); mirror.len()];
        let mut src_class: Vec<Option<Class>> = vec![None; mirror.len()];
        let mut own_class = vec![false; mirror.len()];
        for (i, node) in mirror.iter().enumerate() {
            if let Some(attach) = &node.attach {
                let (at, class) = own_at(scene, attach);
                *src_at.at_mut(i) = at;
                *src_class.at_mut(i) = class;
                *own_class.at_mut(i) = class.is_some();
            }
        }
        for i in (0..mirror.len()).rev() {
            if let Some(parent) = mirror[i].parent {
                let p = parent.index();
                *src_at.at_mut(p) = src_at.at(p).merge(src_at.copy_at(i));
                if !own_class.copy_at(p) && src_class.at(i).is_some() {
                    *src_class.at_mut(p) = src_class.copy_at(i);
                }
            }
        }
        budget.spend(mirror.len() * 4);
        let src_keys: Vec<u64> = mirror.iter().map(|n| key64(n.key)).collect();
        let mut by_class: HashMap<(Class, u64), Vec<u32>> = HashMap::new();
        for (i, node) in mirror.iter().enumerate() {
            if node.kind == NodeKind::Block
                && let Some(class) = src_class.copy_at(i)
            {
                by_class
                    .entry((class, src_keys.copy_at(i)))
                    .or_default()
                    .push(i as u32);
            }
        }
        let meta_start = nodes
            .iter()
            .position(|n| n.parent.is_none() && n.kind() == NodeKind::Meta)
            .unwrap_or(nodes.len()) as u32;
        let len = nodes.len();
        Self {
            scene,
            tree_keys: nodes.iter().map(|n| key64(n.key)).collect(),
            nodes,
            src_keys,
            src_ix: (0..mirror.len()).filter_map(|i| scene.node_ix(i)).collect(),
            tokens,
            tree_bags,
            src_bags,
            rarity,
            src_at,
            by_class,
            placed: vec![None; len],
            inline: vec![None; len],
            cells: HashMap::new(),
            note_pairs: Vec::new(),
            jobs: Vec::new(),
            budget,
            stopped: false,
            meta_start,
        }
    }

    fn top_ctx(&self) -> Ctx {
        Ctx {
            at: At {
                sections: SectionSpan {
                    first: self.scene.first_section(),
                    last: self
                        .scene
                        .section_id(self.scene.sections().len().saturating_sub(1))
                        .unwrap_or(self.scene.first_section()),
                },
                stories: StorySpan::One {
                    story: StoryRef::Body,
                },
            },
            class: Class::Body,
        }
    }

    fn link_all(&mut self, doc: &Pandoc) {
        let ctx = self.top_ctx();
        let tree_top: Vec<u32> = (0..self.meta_start)
            .filter(|&i| self.nodes.at(i as usize).parent.is_none())
            .collect();
        let src_top: Vec<u32> = self
            .scene
            .mirror()
            .iter()
            .enumerate()
            .filter(|(_, n)| n.parent.is_none() && n.kind == NodeKind::Block)
            .map(|(i, _)| i as u32)
            .collect();
        self.jobs.push(Job::Blocks {
            src: src_top,
            tree: tree_top,
            ctx,
        });
        let names: Vec<&str> = doc.meta.0.keys().map(|k| k.as_str()).collect();
        for m in self.meta_start..self.nodes.len() as u32 {
            let node = self.nodes.at(m as usize);
            let Slot::Meta { key } = node.slot else {
                continue;
            };
            if node.parent.is_some() {
                continue;
            }
            let source = names
                .get(key as usize)
                .and_then(|name| self.scene.meta_root(name))
                .map(|ix| ix.index() as u32);
            let format = match source {
                Some(s)
                    if self.src_keys.copy_at(s as usize) == self.tree_keys.copy_at(m as usize) =>
                {
                    self.unchanged(s)
                }
                Some(s) => self.edited(s),
                None => self.new_format(node.role),
            };
            let at = match source {
                Some(s) => self.resolve(s, ctx),
                None => ctx.at,
            };
            self.set(m, format, at);
            self.descend(m, ctx);
        }
        while let Some(job) = self.jobs.pop() {
            if self.budget.is_empty() || self.budget.stopped() {
                self.stopped = true;
                break;
            }
            match job {
                Job::Blocks { src, tree, ctx } => self.blocks(&src, &tree, ctx),
                Job::Children { src, tree, ctx } => self.children(src, tree, ctx),
            }
        }
    }

    fn node_ix(&self, s: u32) -> NodeIx {
        self.src_ix.copy_at(s as usize)
    }

    fn unchanged(&self, s: u32) -> Format {
        Format::Unchanged {
            source: self.node_ix(s),
        }
    }

    fn edited(&self, s: u32) -> Format {
        Format::Edited {
            source: self.node_ix(s),
        }
    }

    fn new_format(&self, role: Role) -> Format {
        Format::New {
            role,
            style: self.scene.style_id_for(role),
        }
    }

    fn set(&mut self, t: u32, format: Format, at: At) {
        let custom_style = self
            .nodes
            .at(t as usize)
            .custom_style
            .and_then(|name| self.scene.style_named(name));
        *self.placed.at_mut(t as usize) = Some(Placed {
            format,
            at,
            custom_style,
        });
    }

    fn resolve(&self, s: u32, ctx: Ctx) -> At {
        let src = self.src_at.copy_at(s as usize);
        clamp(
            At {
                sections: src.sections.unwrap_or(ctx.at.sections),
                stories: src.story.unwrap_or(ctx.at.stories),
            },
            ctx,
        )
    }

    fn flatten(&mut self, side: Side, units: &[u32], divs: &mut Vec<u32>) -> Vec<u32> {
        let mut out = Vec::with_capacity(units.len());
        let mut stack: Vec<u32> = units.iter().rev().copied().collect();
        while let Some(u) = stack.pop() {
            let (transparent, end) = match side {
                Side::Tree => {
                    let n = self.nodes.at(u as usize);
                    (n.is_transparent(), n.end)
                }
                Side::Source => {
                    let n = self.scene.mirror().at(u as usize);
                    (n.transparent, n.end.index() as u32)
                }
            };
            if !transparent {
                out.push(u);
                continue;
            }
            divs.push(u);
            let children = self.child_list(side, u, end);
            stack.extend(children.into_iter().rev());
        }
        self.budget.spend(out.len() + divs.len());
        out
    }

    fn child_list(&self, side: Side, u: u32, end: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut next = u + 1;
        while next < end {
            out.push(next);
            next = match side {
                Side::Tree => self.nodes.at(next as usize).end,
                Side::Source => self.scene.mirror().at(next as usize).end.index() as u32,
            };
        }
        out
    }

    fn groups(&self, side: Side, u: u32) -> Groups {
        let end = match side {
            Side::Tree => self.nodes.at(u as usize).end,
            Side::Source => self.scene.mirror().at(u as usize).end.index() as u32,
        };
        let mut out: Groups = Vec::new();
        for child in self.child_list(side, u, end) {
            let slot = match side {
                Side::Tree => self.nodes.at(child as usize).slot,
                Side::Source => self.scene.mirror().at(child as usize).slot,
            };
            match out.last_mut() {
                Some((last, members)) if *last == slot => members.push(child),
                _ => out.push((slot, vec![child])),
            }
        }
        out
    }

    fn blocks(&mut self, src: &[u32], tree: &[u32], ctx: Ctx) {
        let mut src_divs = Vec::new();
        let mut tree_divs = Vec::new();
        let src = self.flatten(Side::Source, src, &mut src_divs);
        let tree = self.flatten(Side::Tree, tree, &mut tree_divs);
        let mirror = self.scene.mirror();
        let src_keys: Vec<u64> = src
            .iter()
            .map(|&s| self.src_keys.copy_at(s as usize))
            .collect();
        let src_roles: Vec<Role> = src.iter().map(|&s| mirror.at(s as usize).role).collect();
        let tree_keys: Vec<u64> = tree
            .iter()
            .map(|&t| self.tree_keys.copy_at(t as usize))
            .collect();
        let tree_roles: Vec<Role> = tree
            .iter()
            .map(|&t| self.nodes.at(t as usize).role)
            .collect();
        self.budget.spend(4 * (src.len() + tree.len()) + 1);
        let alignment = {
            let (nodes, tree_bags, src_bags, rarity) =
                (&self.nodes, &self.tree_bags, &self.src_bags, &self.rarity);
            let scene = self.scene;
            let mut bags = |side: Side, u: u32, budget: &mut Budget<'_>| match side {
                Side::Source => node_bag(
                    scene,
                    nodes,
                    side,
                    src.copy_at(u as usize),
                    src_bags,
                    budget,
                ),
                Side::Tree => node_bag(
                    scene,
                    nodes,
                    side,
                    tree.copy_at(u as usize),
                    tree_bags,
                    budget,
                ),
            };
            align(
                &Units {
                    keys: &src_keys,
                    roles: &src_roles,
                },
                &Units {
                    keys: &tree_keys,
                    roles: &tree_roles,
                },
                &mut bags,
                rarity,
                &mut self.budget,
            )
        };
        self.place(&src, &tree, &alignment, ctx);
        for &d in tree_divs.iter().rev() {
            let mut at: Option<At> = None;
            for child in self.child_list(Side::Tree, d, self.nodes.at(d as usize).end) {
                if let Some(placed) = self.placed.at(child as usize) {
                    at = Some(match at {
                        None => placed.at,
                        Some(a) => merge_at(a, placed.at),
                    });
                }
            }
            let role = self.nodes.at(d as usize).role;
            self.set(d, Format::New { role, style: None }, at.unwrap_or(ctx.at));
        }
        for &t in &tree {
            let child_ctx = Ctx {
                at: self.placed.at(t as usize).as_ref().map_or(ctx.at, |p| p.at),
                class: ctx.class,
            };
            self.descend(t, child_ctx);
        }
    }

    /// Rules 3 (second scope), 7 and 8 for the units of one sequence.
    fn place(&mut self, src: &[u32], tree: &[u32], alignment: &Alignment, ctx: Ctx) {
        let n = tree.len();
        let mut pos: Vec<Option<u32>> = vec![None; n];
        for &(s, t) in &alignment.positional {
            *pos.at_mut(t as usize) = Some(s);
        }
        let mut prev: Vec<Option<(u32, At)>> = vec![None; n];
        let mut last: Option<(u32, At)> = None;
        for u in 0..n {
            *prev.at_mut(u) = last;
            if let Some(s) = pos.copy_at(u) {
                last = Some((src.copy_at(s as usize), self.resolve(src[s as usize], ctx)));
            }
        }
        let mut next: Option<(u32, At)> = None;
        let mut at_of: Vec<At> = vec![ctx.at; n];
        let mut anchor: Vec<Option<u32>> = vec![None; n];
        for u in (0..n).rev() {
            if let Some(s) = pos.copy_at(u) {
                let at = self.resolve(src.copy_at(s as usize), ctx);
                *at_of.at_mut(u) = at;
                next = Some((src[s as usize], at));
                continue;
            }
            let at = match (prev.copy_at(u), next) {
                (None, None) => At {
                    sections: SectionSpan::one(ctx.at.sections.first),
                    stories: ctx.at.stories,
                },
                (Some((_, l)), None) => At {
                    sections: SectionSpan::one(l.sections.last),
                    stories: l.stories,
                },
                (None, Some((_, r))) => At {
                    sections: SectionSpan::one(r.sections.first),
                    stories: r.stories,
                },
                (Some((_, l)), Some((_, r))) => At {
                    sections: SectionSpan::one(r.sections.first),
                    stories: if l.stories == r.stories {
                        l.stories
                    } else {
                        ctx.at.stories
                    },
                },
            };
            *at_of.at_mut(u) = clamp(at, ctx);
            *anchor.at_mut(u) = prev.at(u).or(next).map(|(s, _)| s);
        }
        self.budget.spend(3 * n + 1);
        for (u, &t) in tree.iter().enumerate() {
            let format = match alignment.pairs.copy_at(u) {
                Some((s, How::Chain | How::Key)) => self.unchanged(src.copy_at(s as usize)),
                Some((s, How::Edited)) => self.edited(src.copy_at(s as usize)),
                None => {
                    let class = match at_of.at(u).stories {
                        StorySpan::One {
                            story: StoryRef::TextBox { .. },
                        } => Class::TextBox,
                        _ => ctx.class,
                    };
                    match self.nearest(
                        class,
                        self.tree_keys.copy_at(t as usize),
                        anchor.at(u).unwrap_or(0),
                    ) {
                        Some(s) => self.unchanged(s),
                        None => self.new_format(self.nodes.at(t as usize).role),
                    }
                }
            };
            self.set(t, format, at_of.copy_at(u));
        }
    }

    /// Rule 3, second scope.
    fn nearest(&mut self, class: Class, key: u64, anchor: u32) -> Option<u32> {
        let list = self.by_class.get(&(class, key))?;
        self.budget
            .spend(64 - (list.len() as u64).leading_zeros() as usize + 1);
        let k = list.partition_point(|&s| s < anchor);
        let after = list.get(k).copied();
        let before = k.checked_sub(1).map(|k| list.copy_at(k));
        match (before, after) {
            (Some(b), Some(a)) if a - anchor < anchor - b => Some(a),
            (Some(b), _) => Some(b),
            (None, a) => a,
        }
    }

    fn descend(&mut self, t: u32, ctx: Ctx) {
        let source = self
            .placed
            .at(t as usize)
            .as_ref()
            .and_then(|p| p.format.source())
            .map(|ix| ix.index() as u32);
        let node = self.nodes.at(t as usize);
        if node.is_leaf()
            && let Some(s) = source
            && let Some(tokens) = self.tokens.at(t as usize)
            && let Some(leaf) = self
                .scene
                .node_ix(s as usize)
                .and_then(|ix| self.scene.leaf(ix))
        {
            let first = ctx.at.sections.first;
            *self.inline.at_mut(t as usize) =
                Some(link_leaf(self.scene, tokens, leaf, first, &mut self.budget));
        }
        if node.end > t + 1 || matches!(node.node, NodeRef::Block(Block::Table(_))) {
            self.jobs.push(Job::Children {
                src: source,
                tree: t,
                ctx,
            });
        }
    }

    fn children(&mut self, src: Option<u32>, t: u32, ctx: Ctx) {
        let tree_groups = self.groups(Side::Tree, t);
        let src_groups = src
            .map(|s| self.groups(Side::Source, s))
            .unwrap_or_default();
        self.budget.spend(tree_groups.len() + src_groups.len() + 1);
        match self.nodes.at(t as usize).node {
            NodeRef::Block(Block::Table(table)) => {
                let rows: Vec<u32> = tree::table_rows(table)
                    .map(|row| row.cells.len() as u32)
                    .collect();
                self.table(src, t, &rows, &tree_groups, &src_groups, ctx);
            }
            NodeRef::Block(Block::DefinitionList(_)) => {
                self.definitions(&tree_groups, &src_groups, ctx);
            }
            _ => {}
        }
        let pick = |groups: &Groups, f: &dyn Fn(&Slot) -> bool| -> Groups {
            groups.iter().filter(|(slot, _)| f(slot)).cloned().collect()
        };
        for slot in [Slot::Top, Slot::Blocks, Slot::Caption] {
            let tree_members: Vec<u32> = pick(&tree_groups, &|s| *s == slot)
                .into_iter()
                .flat_map(|(_, m)| m)
                .collect();
            if tree_members.is_empty() {
                continue;
            }
            let src_members: Vec<u32> = pick(&src_groups, &|s| *s == slot)
                .into_iter()
                .flat_map(|(_, m)| m)
                .collect();
            self.jobs.push(Job::Blocks {
                src: src_members,
                tree: tree_members,
                ctx,
            });
        }
        let is_meta = |s: &Slot| matches!(s, Slot::Meta { .. });
        let tree_meta: Vec<u32> = pick(&tree_groups, &is_meta)
            .into_iter()
            .flat_map(|(_, m)| m)
            .collect();
        if !tree_meta.is_empty() {
            let src_meta = pick(&src_groups, &is_meta)
                .into_iter()
                .flat_map(|(_, m)| m)
                .collect();
            self.jobs.push(Job::Blocks {
                src: src_meta,
                tree: tree_meta,
                ctx,
            });
        }
        let is_item = |s: &Slot| matches!(s, Slot::Item { .. });
        self.unit_jobs(
            &pick(&tree_groups, &is_item),
            &pick(&src_groups, &is_item),
            ctx,
        );
        let is_note = |s: &Slot| matches!(s, Slot::Note { .. });
        let tree_notes = pick(&tree_groups, &is_note);
        if !tree_notes.is_empty() {
            let src_notes = pick(&src_groups, &is_note);
            let note_ctx = Ctx {
                class: Class::Note,
                ..ctx
            };
            let pairs = self.unit_jobs(&tree_notes, &src_notes, note_ctx);
            if let Some(s) = src {
                for (k, pair) in pairs.into_iter().enumerate() {
                    if let (Some(j), Slot::Note { note: tn }) = (pair, tree_notes.at(k).0)
                        && let Slot::Note { note: sn } = src_notes.at(j).0
                    {
                        self.note_pairs.push((s, sn, t, tn));
                    }
                }
            }
        }
    }

    fn unit_jobs(&mut self, tree: &Groups, src: &Groups, ctx: Ctx) -> Vec<Option<usize>> {
        if tree.is_empty() {
            return Vec::new();
        }
        let sets = |groups: &Groups, keys: &[u64]| -> Vec<UnitSet> {
            groups
                .iter()
                .map(|(_, members)| UnitSet {
                    key: combine(members.iter().map(|&m| keys.copy_at(m as usize))),
                    members: members.clone(),
                })
                .collect()
        };
        let tree_sets = sets(tree, &self.tree_keys);
        let src_sets = sets(src, &self.src_keys);
        let pairs = self.align_sets(&src_sets, &tree_sets);
        for (k, (_, members)) in tree.iter().enumerate() {
            let src_members = pairs.at(k).map(|j| src.at(j).1.clone()).unwrap_or_default();
            self.jobs.push(Job::Blocks {
                src: src_members,
                tree: members.clone(),
                ctx,
            });
        }
        pairs
    }

    /// Rules 2 to 5 on the units of rule 10.
    fn align_sets(&mut self, src: &[UnitSet], tree: &[UnitSet]) -> Vec<Option<usize>> {
        let src_keys: Vec<u64> = src.iter().map(|u| u.key).collect();
        let tree_keys: Vec<u64> = tree.iter().map(|u| u.key).collect();
        let src_roles = vec![Role::Body; src.len()];
        let tree_roles = vec![Role::Body; tree.len()];
        let (nodes, tree_bags, src_bags, rarity, scene) = (
            &self.nodes,
            &self.tree_bags,
            &self.src_bags,
            &self.rarity,
            self.scene,
        );
        let mut bags = |side: Side, u: u32, budget: &mut Budget<'_>| {
            let (set, store) = match side {
                Side::Source => (src.at(u as usize), src_bags),
                Side::Tree => (tree.at(u as usize), tree_bags),
            };
            let parts: Vec<Bag> = set
                .members
                .iter()
                .map(|&m| node_bag(scene, nodes, side, m, store, budget))
                .collect();
            Bag::union(&parts)
        };
        let alignment = align(
            &Units {
                keys: &src_keys,
                roles: &src_roles,
            },
            &Units {
                keys: &tree_keys,
                roles: &tree_roles,
            },
            &mut bags,
            rarity,
            &mut self.budget,
        );
        alignment
            .pairs
            .into_iter()
            .map(|p| p.map(|(s, _)| s as usize))
            .collect()
    }

    fn finish(mut self, doc: &'t Pandoc) -> Linked<'s, 't> {
        let ctx = self.top_ctx();
        let mut placed: Vec<Placed> = Vec::with_capacity(self.nodes.len());
        for i in 0..self.nodes.len() {
            let fallback = self
                .nodes
                .at(i)
                .parent
                .and_then(|p| placed.get(p as usize).map(|p: &Placed| p.at))
                .unwrap_or(ctx.at);
            let item = self.placed[i].take().unwrap_or_else(|| Placed {
                format: self.new_format(self.nodes[i].role),
                at: fallback,
                custom_style: None,
            });
            placed.push(item);
        }
        let mut top = ctx.at.sections.first;
        for item in placed.iter_mut().take(self.meta_start as usize) {
            let span = &mut item.at.sections;
            if span.first < top {
                span.first = top;
                span.last = span.last.max(top);
            }
            top = span.first;
        }
        let mut warnings = Vec::new();
        if self.stopped || self.budget.is_empty() {
            warnings.push(LinkWarning {
                name: "scene-link-budget",
                detail:
                    "the link is above its budget, so the remaining blocks have no source format"
                        .into(),
            });
        }
        let mut linked = Linked {
            scene: self.scene,
            doc,
            nodes: self.nodes,
            placed,
            inline: self.inline,
            ghosts: Vec::new(),
            drawn: Vec::new(),
            drawn_sections: Vec::new(),
            meta: Vec::new(),
            warnings,
            steps: 0,
        };
        crate::draw::finish(
            &mut linked,
            &self.cells,
            &self.note_pairs,
            self.meta_start,
            &mut self.budget,
        );
        linked.steps = self.budget.spent();
        linked
    }
}

fn clamp(mut at: At, ctx: Ctx) -> At {
    let (lo, hi) = (ctx.at.sections.first, ctx.at.sections.last);
    at.sections.first = at.sections.first.clamp(lo, hi);
    at.sections.last = at.sections.last.clamp(at.sections.first, hi);
    at
}

fn merge_at(a: At, b: At) -> At {
    At {
        sections: SectionSpan {
            first: a.sections.first.min(b.sections.first),
            last: a.sections.last.max(b.sections.last),
        },
        stories: if a.stories == b.stories {
            a.stories
        } else {
            StorySpan::Mixed
        },
    }
}

fn node_bag(
    scene: &SceneDoc,
    nodes: &[TreeNode<'_>],
    side: Side,
    u: u32,
    store: &[Option<Bag>],
    budget: &mut Budget<'_>,
) -> Bag {
    if let Some(bag) = store.at(u as usize) {
        budget.spend(bag.tokens().len() + 1);
        return bag.clone();
    }
    let end = match side {
        Side::Tree => nodes.at(u as usize).end,
        Side::Source => scene.mirror().at(u as usize).end.index() as u32,
    };
    let parts: Vec<&Bag> = (u + 1..end)
        .filter_map(|i| store.at(i as usize).as_ref())
        .collect();
    budget.spend(parts.iter().map(|b| b.tokens().len()).sum::<usize>() + (end - u) as usize);
    Bag::union(parts)
}
