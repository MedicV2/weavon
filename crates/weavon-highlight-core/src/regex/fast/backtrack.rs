use super::{BailReason, MAX_DEPTH, MAX_TRIES, Node, Pred, Slots};
use crate::regex::characters::is_word_char;
use weavon_ast::slicing::SliceExt as _;

/// The rest of the pattern after a node.
pub(super) enum Cont<'n, 'k> {
    Done,
    /// The parts of a sequence, then `next`.
    Seq {
        items: &'n [Node],
        next: &'k Cont<'n, 'k>,
    },
    /// The end of capture `group` that started at `start`, then `next`.
    Capture {
        group: usize,
        start: usize,
        next: &'k Cont<'n, 'k>,
    },
}

pub(super) struct Run<'i> {
    pub(super) input: &'i str,
    pub(super) slots: Slots,
    pub(super) tries: usize,
    pub(super) steps: usize,
    pub(super) max_steps: usize,
    pub(super) depth: usize,
}

impl Run<'_> {
    /// The character at `pos` and the offset after it.
    #[inline(always)]
    fn next_char(&self, pos: usize) -> Option<(char, usize)> {
        let bytes = self.input.as_bytes();
        let b = *bytes.get(pos)?;
        if b < 128 {
            return Some((char::from(b), pos + 1));
        }
        let c = self.input.get(pos..)?.chars().next()?;
        Some((c, pos + c.len_utf8()))
    }

    #[inline(always)]
    fn charge(&mut self) -> Result<(), BailReason> {
        if self.steps >= self.max_steps {
            return Err(BailReason::Budget);
        }
        self.steps += 1;
        Ok(())
    }

    #[inline(always)]
    fn try_choice(&mut self) -> Result<(), BailReason> {
        self.tries += 1;
        if self.tries > MAX_TRIES {
            return Err(BailReason::Limit);
        }
        Ok(())
    }

    pub(super) fn node(
        &mut self,
        node: &Node,
        pos: usize,
        k: &Cont<'_, '_>,
    ) -> Result<Option<usize>, BailReason> {
        self.charge()?;
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.depth -= 1;
            return Err(BailReason::Limit);
        }
        let out = self.node_inner(node, pos, k);
        self.depth -= 1;
        out
    }

    fn node_inner(
        &mut self,
        node: &Node,
        pos: usize,
        k: &Cont<'_, '_>,
    ) -> Result<Option<usize>, BailReason> {
        match node {
            Node::Char(pred) => match self.next_char(pos) {
                Some((c, after)) if pred.matches(c) => self.proceed(after, k),
                _ => Ok(None),
            },
            Node::Lit(lit) => {
                let n = lit.len();
                if self.steps.saturating_add(n.saturating_sub(1)) >= self.max_steps {
                    self.steps = self.max_steps;
                    return Err(BailReason::Budget);
                }
                self.steps += n.saturating_sub(1);
                if self
                    .input
                    .as_bytes()
                    .get(pos..pos + n)
                    .is_some_and(|slice| slice == &**lit)
                {
                    self.proceed(pos + n, k)
                } else {
                    Ok(None)
                }
            }
            Node::Seq(items) => self.proceed(pos, &Cont::Seq { items, next: k }),
            Node::Alt(alts) => {
                for alt in alts {
                    self.try_choice()?;
                    if let Some(end) = self.node(alt, pos, k)? {
                        return Ok(Some(end));
                    }
                }
                Ok(None)
            }
            Node::Repeat { pred, lazy } => self.repeat(pred, *lazy, pos, k),
            Node::Capture(group, body) => {
                let next = Cont::Capture {
                    group: *group,
                    start: pos,
                    next: k,
                };
                self.node(body, pos, &next)
            }
            Node::Ahead { negative, body } => {
                let saved = self.slots;
                let found = self.node(body, pos, &Cont::Done)?.is_some();
                if *negative {
                    self.slots = saved;
                }
                if found == *negative {
                    self.slots = saved;
                    return Ok(None);
                }
                let out = self.proceed(pos, k)?;
                if out.is_none() {
                    self.slots = saved;
                }
                Ok(out)
            }
            Node::Atomic(body) => {
                let saved = self.slots;
                let Some(end) = self.node(body, pos, &Cont::Done)? else {
                    self.slots = saved;
                    return Ok(None);
                };
                let out = self.proceed(end, k)?;
                if out.is_none() {
                    self.slots = saved;
                }
                Ok(out)
            }
            Node::Begin if pos == 0 => self.proceed(pos, k),
            Node::End if pos == self.input.len() => self.proceed(pos, k),
            Node::Boundary if self.at_word_boundary(pos) => self.proceed(pos, k),
            Node::Null => self.proceed(pos, k),
            Node::Begin | Node::End | Node::Boundary => Ok(None),
        }
    }

    /// At byte 0 and at the end of the input there is always a boundary,
    /// as in the set search.
    #[inline(always)]
    fn at_word_boundary(&self, pos: usize) -> bool {
        let bytes = self.input.as_bytes();
        if pos == 0 || pos >= bytes.len() {
            return true;
        }
        let prev_b = bytes[pos - 1];
        let next_b = bytes[pos];
        if prev_b < 128 && next_b < 128 {
            let pw = prev_b.is_ascii_alphanumeric() || prev_b == b'_';
            let nw = next_b.is_ascii_alphanumeric() || next_b == b'_';
            return pw != nw;
        }
        let prev = self.input.get(..pos).and_then(|s| s.chars().next_back());
        let next = self.input.get(pos..).and_then(|s| s.chars().next());
        match (prev, next) {
            (Some(p), Some(n)) => is_word_char(p) != is_word_char(n),
            _ => true,
        }
    }

    fn repeat(
        &mut self,
        pred: &Pred,
        lazy: bool,
        pos: usize,
        k: &Cont<'_, '_>,
    ) -> Result<Option<usize>, BailReason> {
        if lazy {
            let mut end = pos;
            while let Some((c, after)) = self.next_char(end) {
                if !pred.matches(c) {
                    break;
                }
                end = after;
                self.charge()?;
                self.try_choice()?;
                if let Some(found) = self.proceed(end, k)? {
                    return Ok(Some(found));
                }
            }
            return Ok(None);
        }
        let bytes = self.input.as_bytes();
        let ascii = pred.ascii;
        let mut end = pos;
        let mut budget_left = self.max_steps.saturating_sub(self.steps);
        while end < bytes.len() {
            let b = bytes[end];
            if b < 128 {
                if (ascii >> b) & 1 == 0 {
                    break;
                }
                if budget_left == 0 {
                    self.steps = self.max_steps;
                    return Err(BailReason::Budget);
                }
                budget_left -= 1;
                end += 1;
            } else {
                self.steps = self.max_steps - budget_left;
                let Some((c, after)) = self.next_char(end) else {
                    break;
                };
                if !pred.matches(c) {
                    break;
                }
                self.charge()?;
                budget_left = self.max_steps.saturating_sub(self.steps);
                end = after;
            }
        }
        self.steps = self.max_steps - budget_left;
        // The longest run first, then one character less each time.
        while end > pos {
            self.try_choice()?;
            if let Some(found) = self.proceed(end, k)? {
                return Ok(Some(found));
            }
            if bytes.copy_at(end - 1) < 128 {
                end -= 1;
            } else {
                end = self
                    .input
                    .get(..end)
                    .and_then(|s| s.chars().next_back())
                    .map_or(pos, |c| end - c.len_utf8());
            }
        }
        Ok(None)
    }

    fn proceed(&mut self, mut pos: usize, k: &Cont<'_, '_>) -> Result<Option<usize>, BailReason> {
        match k {
            Cont::Done => Ok(Some(pos)),
            Cont::Seq { items, next } => {
                let mut items = *items;
                // Advance deterministic prefix items iteratively without recursing.
                while let Some((first, rest)) = items.split_first() {
                    match first {
                        Node::Char(pred) => {
                            self.charge()?;
                            match self.next_char(pos) {
                                Some((c, after)) if pred.matches(c) => {
                                    pos = after;
                                    items = rest;
                                }
                                _ => return Ok(None),
                            }
                        }
                        Node::Lit(lit) => {
                            let n = lit.len();
                            if self.steps.saturating_add(n) > self.max_steps {
                                self.steps = self.max_steps;
                                return Err(BailReason::Budget);
                            }
                            self.steps += n;
                            if self
                                .input
                                .as_bytes()
                                .get(pos..pos + n)
                                .is_some_and(|slice| slice == &**lit)
                            {
                                pos += n;
                                items = rest;
                            } else {
                                return Ok(None);
                            }
                        }
                        Node::Begin => {
                            self.charge()?;
                            if pos != 0 {
                                return Ok(None);
                            }
                            items = rest;
                        }
                        Node::End => {
                            self.charge()?;
                            if pos != self.input.len() {
                                return Ok(None);
                            }
                            items = rest;
                        }
                        Node::Boundary => {
                            self.charge()?;
                            if !self.at_word_boundary(pos) {
                                return Ok(None);
                            }
                            items = rest;
                        }
                        Node::Null => {
                            self.charge()?;
                            items = rest;
                        }
                        _ => {
                            let k = Cont::Seq { items: rest, next };
                            return self.node(first, pos, &k);
                        }
                    }
                }
                self.proceed(pos, next)
            }
            Cont::Capture { group, start, next } => {
                let slot = self.slots.get_mut(*group).ok_or(BailReason::Limit)?;
                let old = slot.replace((*start, pos - start));
                let out = self.proceed(pos, next)?;
                if out.is_none()
                    && let Some(slot) = self.slots.get_mut(*group)
                {
                    *slot = old;
                }
                Ok(out)
            }
        }
    }
}
