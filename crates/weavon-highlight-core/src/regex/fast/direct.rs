use super::{Bail, Chars, GROUPS, Node, Pred, Slots, may_be_wide};
use weavon_ast::slicing::SliceExt as _;

/// Direct flat matcher for the most common capture-free regex shapes
/// (identifiers, integer literals, simple character runs, exact ASCII literals).
/// Avoids constructing `Run` / `Cont` recursion frames and stack `Slots`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Direct {
    Lit(Box<[u8]>),
    Repeat(Pred),
    CharThenRepeat {
        first: Pred,
        rest: Pred,
    },
    CharRepeatOpt {
        first: Pred,
        rest: Pred,
        opt: Pred,
    },
    Char2Repeat {
        first: Pred,
        second: Pred,
        rest: Pred,
    },
}

impl Direct {
    pub(super) fn from_node(node: &Node) -> Option<Self> {
        match node {
            Node::Lit(bytes) => Some(Direct::Lit(bytes.clone())),
            Node::Repeat { pred, lazy: false } => Some(Direct::Repeat(pred.clone())),
            Node::Seq(items) => match items.as_ref() {
                [Node::Char(first), Node::Alt(alts)] => match alts.as_ref() {
                    [
                        Node::Repeat {
                            pred: rest,
                            lazy: false,
                        },
                        Node::Null,
                    ] => Some(Direct::CharThenRepeat {
                        first: first.clone(),
                        rest: rest.clone(),
                    }),
                    _ => None,
                },
                [Node::Char(first), Node::Alt(alts1), Node::Alt(alts2)] => {
                    match (alts1.as_ref(), alts2.as_ref()) {
                        (
                            [
                                Node::Repeat {
                                    pred: rest,
                                    lazy: false,
                                },
                                Node::Null,
                            ],
                            [Node::Char(opt), Node::Null],
                        ) if Chars::of(rest).disjoint(Chars::of(opt)) => {
                            Some(Direct::CharRepeatOpt {
                                first: first.clone(),
                                rest: rest.clone(),
                                opt: opt.clone(),
                            })
                        }
                        _ => None,
                    }
                }
                [
                    Node::Char(first),
                    Node::Char(second),
                    Node::Repeat {
                        pred: rest,
                        lazy: false,
                    },
                ] => Some(Direct::Char2Repeat {
                    first: first.clone(),
                    second: second.clone(),
                    rest: rest.clone(),
                }),
                _ => None,
            },
            _ => None,
        }
    }

    #[inline(always)]
    fn scan_one(pred: &Pred, input: &str, pos: usize) -> Option<usize> {
        let bytes = input.as_bytes();
        let &b = bytes.get(pos)?;
        if b < 128 {
            ((pred.ascii >> b) & 1 == 1).then_some(pos + 1)
        } else {
            let c = input.get(pos..)?.chars().next()?;
            pred.matches(c).then_some(pos + c.len_utf8())
        }
    }

    #[inline(always)]
    fn scan_repeat(
        pred: &Pred,
        input: &str,
        mut pos: usize,
        steps: &mut usize,
        max_steps: usize,
    ) -> Result<usize, Bail> {
        let bytes = input.as_bytes();
        let ascii = pred.ascii;
        let mut budget_left = max_steps.saturating_sub(*steps);
        while pos < bytes.len() {
            let b = bytes[pos];
            if b < 128 {
                if (ascii >> b) & 1 == 0 {
                    break;
                }
                if budget_left == 0 {
                    return Err(Bail {
                        steps: max_steps,
                        budget_exhausted: true,
                    });
                }
                budget_left -= 1;
                pos += 1;
            } else {
                let Some(c) = input.get(pos..).and_then(|s| s.chars().next()) else {
                    break;
                };
                if !pred.matches(c) {
                    break;
                }
                if budget_left == 0 {
                    return Err(Bail {
                        steps: max_steps,
                        budget_exhausted: true,
                    });
                }
                budget_left -= 1;
                pos += c.len_utf8();
            }
        }
        *steps = max_steps - budget_left;
        Ok(pos)
    }

    #[inline]
    pub(super) fn run(
        &self,
        input: &str,
        max_steps: usize,
    ) -> Result<(Option<usize>, usize), Bail> {
        if max_steps == 0 {
            return Err(Bail {
                steps: 0,
                budget_exhausted: true,
            });
        }
        match self {
            Direct::Lit(lit) => {
                let n = lit.len();
                if n > max_steps {
                    return Err(Bail {
                        steps: max_steps,
                        budget_exhausted: true,
                    });
                }
                if input
                    .as_bytes()
                    .get(..n)
                    .is_some_and(|slice| slice == &**lit)
                {
                    Ok((Some(n), n))
                } else {
                    Ok((None, n))
                }
            }
            Direct::Repeat(pred) => {
                let mut steps = 1usize;
                let end = Self::scan_repeat(pred, input, 0, &mut steps, max_steps)?;
                Ok(((end > 0).then_some(end), steps))
            }
            Direct::CharThenRepeat { first, rest } => {
                let Some(pos) = Self::scan_one(first, input, 0) else {
                    return Ok((None, 1));
                };
                let mut steps = 2usize.min(max_steps);
                if max_steps < 2 {
                    return Err(Bail {
                        steps: max_steps,
                        budget_exhausted: true,
                    });
                }
                let end = Self::scan_repeat(rest, input, pos, &mut steps, max_steps)?;
                Ok((Some(end), steps))
            }
            Direct::CharRepeatOpt { first, rest, opt } => {
                let Some(pos) = Self::scan_one(first, input, 0) else {
                    return Ok((None, 1));
                };
                if max_steps < 2 {
                    return Err(Bail {
                        steps: max_steps,
                        budget_exhausted: true,
                    });
                }
                let mut steps = 2usize;
                let mut end = Self::scan_repeat(rest, input, pos, &mut steps, max_steps)?;
                if let Some(after_opt) = Self::scan_one(opt, input, end) {
                    if steps >= max_steps {
                        return Err(Bail {
                            steps: max_steps,
                            budget_exhausted: true,
                        });
                    }
                    steps += 1;
                    end = after_opt;
                }
                Ok((Some(end), steps))
            }
            Direct::Char2Repeat {
                first,
                second,
                rest,
            } => {
                let Some(p1) = Self::scan_one(first, input, 0) else {
                    return Ok((None, 1));
                };
                if max_steps < 2 {
                    return Err(Bail {
                        steps: max_steps,
                        budget_exhausted: true,
                    });
                }
                let Some(p2) = Self::scan_one(second, input, p1) else {
                    return Ok((None, 2));
                };
                let mut steps = 2usize;
                let end = Self::scan_repeat(rest, input, p2, &mut steps, max_steps)?;
                Ok(((end > p2).then_some(end), steps))
            }
        }
    }
}

/// Direct flat matcher for common single-capture string-opener shapes like
/// `[uUrR]?("""|''')` and `("""|''')`, avoiding recursive `Run::node` frames.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DirectCaptureAlt2 {
    prefix: Option<Pred>,
    group: usize,
    lit1: Box<[u8]>,
    lit2: Box<[u8]>,
}

impl DirectCaptureAlt2 {
    fn ascii_lit(node: &Node) -> Option<Box<[u8]>> {
        match node {
            Node::Lit(bytes) if !bytes.is_empty() && bytes.iter().all(|&b| b < 128) => {
                Some(bytes.clone())
            }
            Node::Char(pred)
                if pred.ascii.count_ones() == 1
                    && pred.other.as_ref().is_none_or(|p| !may_be_wide(p)) =>
            {
                let b = pred.ascii.trailing_zeros() as u8;
                Some(Box::from([b]))
            }
            _ => None,
        }
    }

    pub(super) fn from_node(node: &Node) -> Option<Self> {
        let (prefix, cap_node) = match node {
            Node::Capture(..) => (None, node),
            Node::Seq(items) => match items.as_ref() {
                [Node::Alt(alts), cap @ Node::Capture(..)] => match alts.as_ref() {
                    [Node::Char(p), Node::Null] => (Some(p.clone()), cap),
                    _ => return None,
                },
                _ => return None,
            },
            _ => return None,
        };
        let Node::Capture(group, inner) = cap_node else {
            return None;
        };
        if *group >= GROUPS {
            return None;
        }
        let Node::Alt(alts) = inner.as_ref() else {
            return None;
        };
        let [a, b] = alts.as_ref() else {
            return None;
        };
        let lit1 = Self::ascii_lit(a)?;
        let lit2 = Self::ascii_lit(b)?;
        if let Some(p) = &prefix
            && ((p.ascii >> lit1.copy_at(0)) & 1 != 0 || (p.ascii >> lit2.copy_at(0)) & 1 != 0)
        {
            return None;
        }
        Some(Self {
            prefix,
            group: *group,
            lit1,
            lit2,
        })
    }

    #[inline]
    pub(super) fn run(
        &self,
        input: &str,
        slots: &mut Slots,
        max_steps: usize,
    ) -> Result<(Option<usize>, usize), Bail> {
        let mut start = 0usize;
        let mut steps = 0usize;
        if let Some(prefix) = &self.prefix {
            if max_steps == 0 {
                return Err(Bail {
                    steps: 0,
                    budget_exhausted: true,
                });
            }
            steps = 1;
            if let Some(p1) = Direct::scan_one(prefix, input, 0) {
                start = p1;
            }
        }
        let tail = input.as_bytes().get(start..).unwrap_or(&[]);
        for lit in [&*self.lit1, &*self.lit2] {
            let need = steps + lit.len();
            if need > max_steps {
                return Err(Bail {
                    steps: max_steps,
                    budget_exhausted: true,
                });
            }
            if tail.starts_with(lit) {
                *slots.at_mut(self.group) = Some((start, lit.len()));
                return Ok((Some(start + lit.len()), need.max(1)));
            }
            steps += 1;
        }
        Ok((None, steps.max(1)))
    }
}
