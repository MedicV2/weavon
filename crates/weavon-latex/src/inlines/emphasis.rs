use super::*;

/// Collects the inlines with each level of `Emph` and `Strong` removed.
pub(super) fn without_emphasis<'i>(
    inlines: &'i [Inline],
    out: &mut Vec<&'i Inline>,
    budget: usize,
) -> Result<()> {
    let budget = budget.checked_sub(1).ok_or_else(crate::too_deep)?;
    for inline in inlines {
        match inline {
            Inline::Emph(inner) | Inline::Strong(inner) => without_emphasis(inner, out, budget)?,
            other => out.push(other),
        }
    }
    Ok(())
}

/// Visits an emphasis command and the emphasis commands in it. Each one that
/// holds a note that is not one paragraph goes into `split`. Returns `true`
/// when `inline` goes into `split`.
fn mark_split_emphasis(
    inline: &Inline,
    budget: usize,
    seen: &mut HashSet<usize>,
    split: &mut HashSet<usize>,
) -> bool {
    let (Inline::Emph(inlines)
    | Inline::Strong(inlines)
    | Inline::Underline(inlines)
    | Inline::Strikeout(inlines)) = inline
    else {
        return matches!(inline, Inline::Note(blocks) if is_complex_note(blocks));
    };
    let key = std::ptr::from_ref(inline) as usize;
    seen.insert(key);
    let Some(budget) = budget.checked_sub(1) else {
        return false;
    };
    let mut holds = false;
    for child in inlines {
        holds |= mark_split_emphasis(child, budget, seen, split);
    }
    if holds {
        split.insert(key);
    }
    holds
}

impl LatexWriter<'_> {
    /// Renders a command of the `soul` package, which needs code and math in
    /// an `\mbox`.
    fn write_soul(&mut self, name: &str, inlines: &[Inline]) -> Result<()> {
        let was_in_soul = self.in_soul;
        self.in_soul = true;
        let result = self.write_command(name, inlines);
        self.in_soul = was_in_soul;
        result
    }

    /// Renders `\emph`, `\textbf`, `\ul` or `\st`. Out of Beamer, a note
    /// that is not one paragraph goes after the command, and the command
    /// starts again after the note, as in Pandoc.
    pub(super) fn write_emphasis(
        &mut self,
        name: &str,
        inline: &Inline,
        inlines: &[Inline],
    ) -> Result<()> {
        if self.beamer
            || inlines.iter().all(|child| {
                matches!(
                    child,
                    Inline::Str(_)
                        | Inline::Space
                        | Inline::SoftBreak
                        | Inline::LineBreak
                        | Inline::Code(..)
                        | Inline::Math(..)
                        | Inline::RawInline(..)
                )
            })
        {
            return self.write_emphasis_command(name, inlines);
        }
        let key = std::ptr::from_ref(inline) as usize;
        if !self.emphasis_seen.contains(&key) {
            let budget = self.max_depth.saturating_sub(self.depth);
            mark_split_emphasis(
                inline,
                budget,
                &mut self.emphasis_seen,
                &mut self.emphasis_split,
            );
        }
        if !self.emphasis_split.contains(&key) {
            return self.write_emphasis_command(name, inlines);
        }
        let parts = self.emphasis_parts(name, inlines)?;
        for part in parts {
            self.emit(part);
        }
        Ok(())
    }

    fn write_emphasis_command(&mut self, name: &str, inlines: &[Inline]) -> Result<()> {
        if name == "ul" || name == "st" {
            self.write_soul(name, inlines)
        } else {
            self.write_command(name, inlines)
        }
    }

    /// The parts of an emphasis command that a note splits: each segment in
    /// the command, with each note between two segments.
    fn emphasis_parts(&mut self, name: &str, inlines: &[Inline]) -> Result<Vec<Tape>> {
        let soul = name == "ul" || name == "st";
        let mut parts = Vec::new();
        let mut segment = Tape::default();
        let mut start = 0;
        let wrap = |writer: &mut Self, seg: Tape| -> Tape {
            writer
                .record(|w| {
                    w.out.text_parts(&["\\", name, "{"]);
                    w.emit(seg);
                    w.out.text("}");
                    Ok(())
                })
                .unwrap_or_default()
        };
        for (index, child) in inlines.iter().enumerate() {
            let key = std::ptr::from_ref(child) as usize;
            let is_note = matches!(child, Inline::Note(blocks) if is_complex_note(blocks));
            if !is_note && !self.emphasis_split.contains(&key) {
                continue;
            }
            let chunk = self.record(|w| w.write_soul_seq(soul, inlines.at(start..index)))?;
            segment.append(&chunk);
            self.out.recycle(chunk);
            start = index + 1;
            if is_note {
                let seg = std::mem::take(&mut segment);
                parts.push(wrap(self, seg));
                parts.push(self.record(|w| w.write_inline(child))?);
                continue;
            }
            let (Inline::Emph(inner)
            | Inline::Strong(inner)
            | Inline::Underline(inner)
            | Inline::Strikeout(inner)) = child
            else {
                continue;
            };
            let inner_name = match child {
                Inline::Emph(_) => "emph",
                Inline::Strong(_) => "textbf",
                Inline::Underline(_) => "ul",
                _ => "st",
            };
            self.enter()?;
            let inner_parts = self.emphasis_parts(inner_name, inner);
            self.leave();
            for (position, part) in inner_parts?.into_iter().enumerate() {
                if position % 2 == 0 {
                    segment.append(&part);
                    self.out.recycle(part);
                } else {
                    let seg = std::mem::take(&mut segment);
                    parts.push(wrap(self, seg));
                    parts.push(part);
                }
            }
        }
        let tail = self.record(|w| w.write_soul_seq(soul, inlines.at(start..)))?;
        segment.append(&tail);
        self.out.recycle(tail);
        parts.push(wrap(self, segment));
        Ok(parts)
    }

    fn write_soul_seq(&mut self, soul: bool, inlines: &[Inline]) -> Result<()> {
        let was_in_soul = self.in_soul;
        self.in_soul |= soul;
        let result = self.write_inlines(inlines);
        self.in_soul = was_in_soul;
        result
    }
}
