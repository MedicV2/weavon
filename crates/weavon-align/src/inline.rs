//! Rule 9: the inline link of a leaf.

use weavon_ast::align::{Budget, Edit, SearchLimits, myers};
use weavon_ast::slicing::SliceExt as _;
use weavon_scene::tokens::{LeafTokens, RunToken};
use weavon_scene::{LeafSource, RunFormatId, SceneDoc, SectionId};

use crate::chain::MYERS_CAP;
use crate::{InlineLink, InlineSpan, Restyle, RunRange, SectionChange, TokenRange};

pub(crate) fn link_leaf(
    scene: &SceneDoc,
    tree: &LeafTokens,
    source: &LeafSource,
    first: SectionId,
    budget: &mut Budget<'_>,
) -> InlineLink {
    let tt = tree.tokens();
    let st = source.tokens().tokens();
    let runs = source.runs();
    let map = source.map();
    budget.spend(tt.len() + st.len() + 1);
    let same = match_tokens(tree, source.tokens(), budget);
    let mut mapped = vec![false; runs.len()];
    for r in map.iter().flatten() {
        if let Some(slot) = mapped.get_mut(*r as usize) {
            *slot = true;
        }
    }
    let mut builder = Builder {
        scene,
        runs,
        spans: Vec::new(),
        sections: Vec::new(),
        section: first,
        open: None,
    };
    let mut last: Option<(u32, u32, u32)> = None;
    let mut typed_start: Option<u32> = None;
    for (i, &j) in same.iter().enumerate() {
        let i = i as u32;
        let kept = j.and_then(|j| map.get(j as usize).copied().flatten().map(|r| (j, r)));
        let Some((j, r)) = kept else {
            builder.close();
            typed_start.get_or_insert(i);
            continue;
        };
        if let Some(start) = typed_start.take() {
            let format = typed_format(scene, runs, map, last.map(|(_, j, _)| j), Some(j));
            builder.spans.push(InlineSpan::Typed {
                tree: TokenRange { start, end: i },
                format,
            });
        }
        let restyle = restyle(scene, tree, source.tokens(), i, j);
        if let Some((pi, pj, pr)) = last
            && pi + 1 == i
            && pj + 1 == j
            && pr + 1 < r
            && (pr + 1..r).all(|x| !mapped.copy_at(x as usize))
            && runs.at(pr as usize).para == runs.at(r as usize).para
        {
            builder.close();
            builder.spans.push(InlineSpan::SourceOnly {
                source: range(runs, pr + 1, r - 1),
            });
        }
        builder.kept(i, r, restyle);
        last = Some((i, j, r));
    }
    builder.close();
    if let Some(start) = typed_start {
        let format = typed_format(scene, runs, map, last.map(|(_, j, _)| j), None);
        builder.spans.push(InlineSpan::Typed {
            tree: TokenRange {
                start,
                end: tt.len() as u32,
            },
            format,
        });
    }
    InlineLink {
        spans: builder.spans,
        sections: builder.sections,
    }
}

fn match_tokens(
    tree: &LeafTokens,
    source: &LeafTokens,
    budget: &mut Budget<'_>,
) -> Vec<Option<u32>> {
    let (a, b) = (source.tokens(), tree.tokens());
    let eq = |i: usize, j: usize| a.at(i).kind == b.at(j).kind && a[i].key() == b[j].key();
    let mut same = vec![None; b.len()];
    let (mut lo, mut hi_a, mut hi_b) = (0usize, a.len(), b.len());
    while lo < hi_a && lo < hi_b && eq(lo, lo) {
        *same.at_mut(lo) = Some(lo as u32);
        lo += 1;
    }
    while hi_a > lo && hi_b > lo && eq(hi_a - 1, hi_b - 1) {
        hi_a -= 1;
        hi_b -= 1;
        *same.at_mut(hi_b) = Some(hi_a as u32);
    }
    let (n, m) = (hi_a - lo, hi_b - lo);
    if n > 0 && m > 0 {
        let limits = SearchLimits {
            max_edit_distance: MYERS_CAP,
            max_work: (MYERS_CAP + 1) * (n + m + MYERS_CAP + 1),
        };
        if let Some(edits) = myers(n, m, limits, budget, |i, j| eq(lo + i, lo + j)) {
            let (mut i, mut j) = (lo, lo);
            for edit in edits {
                match edit {
                    Edit::Same => {
                        *same.at_mut(j) = Some(i as u32);
                        i += 1;
                        j += 1;
                    }
                    Edit::Old => i += 1,
                    Edit::New => j += 1,
                }
            }
        }
    }
    same
}

fn restyle(
    scene: &SceneDoc,
    tree: &LeafTokens,
    source: &LeafTokens,
    i: u32,
    j: u32,
) -> Option<Restyle> {
    let t = tree.tokens().at(i as usize);
    let s = source.tokens().at(j as usize);
    let tree_style = tree.style_of(t.markup);
    if t.markup.flags == s.markup.flags && tree_style == source.style_of(s.markup) {
        return None;
    }
    Some(Restyle {
        markup: t.markup,
        style: tree_style.and_then(|name| scene.style_named(name)),
    })
}

fn typed_format(
    scene: &SceneDoc,
    runs: &[RunToken],
    map: &[Option<u32>],
    before: Option<u32>,
    after: Option<u32>,
) -> RunFormatId {
    let from = before.map_or(0, |j| j as usize + 1);
    let to = after.map_or(map.len(), |j| j as usize);
    let replaced = map
        .get(from..to)
        .and_then(|slice| slice.iter().flatten().next());
    let run_of = |j: u32| map.get(j as usize).copied().flatten();
    let pick = replaced
        .copied()
        .or_else(|| before.and_then(run_of))
        .or_else(|| after.and_then(run_of))
        .or_else(|| (!runs.is_empty()).then_some(0));
    pick.and_then(|r| runs.get(r as usize))
        .map_or(scene.defaults().run, |token| run_format(scene, token))
}

fn run_format(scene: &SceneDoc, token: &RunToken) -> RunFormatId {
    let para = scene.para(token.para);
    para.runs
        .get(token.start.run as usize)
        .map_or(para.mark, |run| run.format)
}

fn range(runs: &[RunToken], first: u32, last: u32) -> RunRange {
    RunRange {
        para: runs.at(first as usize).para,
        start: runs[first as usize].start,
        end: runs.at(last as usize).end,
    }
}

struct Builder<'a> {
    scene: &'a SceneDoc,
    runs: &'a [RunToken],
    spans: Vec<InlineSpan>,
    sections: Vec<SectionChange>,
    section: SectionId,
    open: Option<(u32, u32, u32, u32, Option<Restyle>)>,
}

impl Builder<'_> {
    fn kept(&mut self, i: u32, r: u32, restyle: Option<Restyle>) {
        let para = self.runs.at(r as usize).para;
        if let Some(section) = self.scene.para_section(para)
            && section != self.section
        {
            self.close();
            self.sections.push(SectionChange { token: i, section });
            self.section = section;
        }
        if let Some((_, end, _, last, open_restyle)) = &mut self.open
            && *end == i
            && *last + 1 == r
            && self.runs.at(*last as usize).para == para
            && *open_restyle == restyle
        {
            *end = i + 1;
            *last = r;
            return;
        }
        self.close();
        self.open = Some((i, i + 1, r, r, restyle));
    }

    fn close(&mut self) {
        if let Some((start, end, first, last, restyle)) = self.open.take() {
            self.spans.push(InlineSpan::Kept {
                tree: TokenRange { start, end },
                source: range(self.runs, first, last),
                restyle,
            });
        }
    }
}
