use super::*;
use weavon_ast::slicing::SliceExt as _;

#[derive(Debug, Clone, Copy)]
pub(super) struct DelimSpec {
    pub(super) intraword: bool,
    pub(super) ignore_punct: bool,
    pub(super) single: Option<Ctor>,
    double: Option<Ctor>,
    pub(super) unmatched: char,
}

pub(super) fn delim_spec(config: &Config, ch: u8) -> Option<DelimSpec> {
    match ch {
        b'*' => Some(DelimSpec {
            intraword: true,
            ignore_punct: false,
            single: Some(Ctor::Emph),
            double: Some(Ctor::Strong),
            unmatched: '*',
        }),
        b'_' => Some(DelimSpec {
            intraword: false,
            ignore_punct: false,
            single: Some(Ctor::Emph),
            double: Some(Ctor::Strong),
            unmatched: '_',
        }),
        b'~' if config.strikeout || config.subscript => Some(DelimSpec {
            intraword: true,
            ignore_punct: true,
            single: config.subscript.then_some(Ctor::Subscript),
            double: config.strikeout.then_some(Ctor::Strikeout),
            unmatched: '~',
        }),
        b'^' if config.superscript => Some(DelimSpec {
            intraword: true,
            ignore_punct: true,
            single: Some(Ctor::Superscript),
            double: None,
            unmatched: '^',
        }),
        b'\'' if config.smart => Some(DelimSpec {
            intraword: false,
            ignore_punct: false,
            single: Some(Ctor::SingleQuoted),
            double: None,
            unmatched: '\u{2019}',
        }),
        b'"' if config.smart => Some(DelimSpec {
            intraword: false,
            ignore_punct: false,
            single: Some(Ctor::DoubleQuoted),
            double: None,
            unmatched: '\u{201C}',
        }),
        _ => None,
    }
}

#[inline]
fn delim_bottom_slot(ch: u8, can_open: bool, rem: usize) -> usize {
    let ch_idx = match ch {
        b'*' => 0,
        b'_' => 1,
        b'~' => 2,
        b'^' => 3,
        b'\'' => 4,
        _ => 5,
    };
    ch_idx * 6 + usize::from(can_open) * 3 + rem
}

/// The rule of `delimsMatch` in `Commonmark/Inlines.hs`. It uses the lengths of the runs
/// in the source, not the lengths that are left.
fn delims_match(open: &Run, close: &Run) -> bool {
    let both = (open.can_open && open.can_close) || (close.can_open && close.can_close);
    open.can_open
        && close.can_close
        && open.ch == close.ch
        && (open.spec.single.is_some() || open.count.min(close.count) >= 2)
        && (!both || close.orig.is_multiple_of(3) || !(open.orig + close.orig).is_multiple_of(3))
}

impl<'a, 'e> Parser<'a, 'e> {
    fn run_at(&self, index: usize) -> Option<Run> {
        match self.nodes.get(index) {
            Some(Node {
                kind: Kind::Delim(run),
                ..
            }) => Some(*run),
            _ => None,
        }
    }

    fn use_delims(&mut self, index: usize, used: usize) {
        if let Some(Node {
            kind: Kind::Delim(run),
            ..
        }) = self.nodes.get_mut(index)
        {
            run.count -= used;
        }
    }

    /// Matches the delimiter runs of the nodes after `after` (of all nodes for `None`).
    ///
    /// This is a port of `processEmphasis` and `processEm` of `Commonmark/Inlines.hs`
    /// (`commonmark` 0.3.1). The search for an opener goes left over each node, not only
    /// over the runs, because the place of an element can stop the search.
    pub(super) fn process_emphasis(&mut self, after: Option<usize>) {
        let mut right = match after {
            Some(a) => self.next_node(a),
            None => self.head,
        };
        while let Some(r) = right {
            crate::steps::add(1);
            if self.run_at(r).is_some_and(|run| run.can_open) {
                break;
            }
            right = self.next_node(r);
        }
        // For each kind of closer, the place of the last closer that found no opener
        // (`stackBottoms`). 6 delimiter chars x 2 `can_open` x 3 `count % 3` = 36 fixed slots.
        let mut bottoms = [usize::MAX; 36];
        while let Some(r) = right {
            crate::steps::add(1);
            let Some(close) = self.run_at(r).filter(|run| run.can_close) else {
                right = self.next_node(r);
                continue;
            };
            let slot = delim_bottom_slot(close.ch, close.can_open, close.count % 3);
            let bottom = bottoms[slot];
            let mut found = None;
            let mut left = self.nodes.get(r).and_then(|n| n.prev);
            while let Some(l) = left {
                crate::steps::add(1);
                if Some(l) == after {
                    break;
                }
                let Some(node) = self.nodes.get(l) else { break };
                if let Kind::Delim(open) = &node.kind
                    && delims_match(open, &close)
                {
                    found = Some((l, *open));
                    break;
                }
                if bottom != usize::MAX && node.pos <= bottom {
                    break;
                }
                left = node.prev;
            }
            let matched = found.filter(|&(l, _)| {
                let mut depth = 0;
                if !self.exhausted {
                    let mut cursor = self.next_node(l);
                    while let Some(index) = cursor {
                        crate::steps::add(1);
                        if index == r {
                            break;
                        }
                        depth = depth.max(self.node_depth(index));
                        cursor = self.next_node(index);
                    }
                }
                self.exhausted = self.exhausted || depth + 1 >= self.env.depth_budget;
                !self.exhausted
            });
            let Some((l, open)) = matched else {
                if let Some(node) = self.nodes.get(r) {
                    bottoms[slot] = node.pos;
                }
                right = self.next_node(r);
                continue;
            };
            let (ctor, used) = match (close.spec.single, close.spec.double) {
                (_, Some(double)) if open.count.min(close.count) >= 2 => (Some(double), 2),
                (Some(single), _) => (Some(single), 1),
                _ => (None, 1),
            };
            self.use_delims(l, used);
            self.use_delims(r, used);
            let (children, depth) = self.take_between(l, Some(r));
            let kind = match make(ctor, children) {
                Ok(inline) => Kind::Inline(inline, depth + 1),
                Err(children) => {
                    let mut out = Inlines::new();
                    let mark = (close.ch as char).to_string();
                    out.text(&mark);
                    out.extend(children);
                    out.text(&mark);
                    Kind::Many(out.into_vec(), depth)
                }
            };
            let start = self.nodes.at(l).source.start;
            let end = self.nodes.at(r).source.start;
            let index = self.insert_after(l, kind);
            if self.positions.is_some() || self.env.spans.is_some() {
                let start = start + open.count - used;
                self.nodes[index].source = start..end + used;
                self.nodes[l].source.end = start;
                self.nodes[r].source.end = end + close.count - used;
            }
            if open.count == used {
                self.unlink(l);
            }
            if close.count == used {
                right = self.next_node(r);
                self.unlink(r);
            }
        }
    }
}
