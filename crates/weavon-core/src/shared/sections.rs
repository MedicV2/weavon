//! Groups document blocks into sections.

use weavon_ast::slicing::EditExt as _;
use weavon_ast::{Attr, Block, Inline, Text};

use crate::{Error, Result};

/// Finds the default slide level. A heading counts if content follows it
/// in the same block list. The search skips that content block, including
/// a div. It searches other divs and caps the result at level 6.
pub fn slide_level<'a>(blocks: impl IntoIterator<Item = &'a Block>) -> i64 {
    fn scan<'a>(
        blocks: impl Iterator<Item = &'a Block>,
        mut least: i64,
        work: &mut Vec<(i64, &'a [Block])>,
    ) -> i64 {
        let mut blocks = blocks.peekable();
        while let Some(block) = blocks.next() {
            match block {
                Block::Header(b)
                    if b.0 < least
                        && blocks.peek().is_some_and(|next| {
                            !matches!(next, Block::Header(..) | Block::HorizontalRule)
                        }) =>
                {
                    let (level, ..) = &**b;
                    least = *level;
                    blocks.next();
                }
                Block::Div(b) => {
                    let (_, content) = &**b;
                    work.push((least, content))
                }
                _ => {}
            }
        }
        least
    }

    let mut work = Vec::new();
    let mut lowest = scan(blocks.into_iter(), 6, &mut work);
    while let Some((least, blocks)) = work.pop() {
        lowest = lowest.min(scan(blocks.iter(), least, &mut work));
    }
    lowest
}

/// Replaces top-level horizontal rules with untitled slide headings.
/// Adds an untitled heading when the document starts with slide content
/// or has no blocks. Nested blocks stay as they are.
/// A heading with a single NUL character marks an untitled slide.
pub fn prepare_slides(mut blocks: Vec<Block>, level: i64, depth: usize) -> Result<Vec<Block>> {
    if depth == 0 {
        return Err(Error::App(super::text_from(
            "the value is nested deeper than the limit of 0 levels",
        )));
    }
    let untitled = || {
        Block::header(
            level,
            Attr::default(),
            vec![Inline::Str(super::text_from("\0"))],
        )
    };
    let starts_with_heading = |block: &Block| matches!(block, Block::Header(b) if b.0 <= level);
    let starts_slide = match blocks.first() {
        Some(Block::HorizontalRule) => true,
        Some(Block::Div(b)) => {
            let (_, inner) = &**b;
            inner.first().is_some_and(starts_with_heading)
        }
        Some(block) => starts_with_heading(block),
        None => false,
    };
    for block in &mut blocks {
        if matches!(block, Block::HorizontalRule) {
            *block = untitled();
        }
    }
    if !starts_slide {
        blocks.insert_at(0, untitled());
    }
    Ok(blocks)
}

/// The state of the section numbers.
struct Sections {
    number: bool,
    /// The level of a heading with the number `1`, `2` and so on.
    top_level: i64,
    /// The change of the level of each heading that starts a section.
    shift: i64,
    /// Sparse `(level_index, counter)` pairs in strictly increasing index order.
    counters: Vec<(usize, u64)>,
    max_depth: usize,
    /// Optional remaining byte budget for formatted section numbers.
    max_number_bytes: Option<usize>,
}

/// Puts each heading and the blocks that follow it into a `Div` with the
/// class `section`, as `pandoc.utils.make_sections` does. A result with a
/// list of blocks deeper than `max_depth` gives the depth error before it
/// is complete.
pub fn make_sections(
    blocks: Vec<Block>,
    number: bool,
    base_level: Option<i64>,
    max_depth: usize,
) -> Result<Vec<Block>> {
    make_sections_with_budget(blocks, number, base_level, max_depth, None)
}

/// Like [`make_sections`], with an optional byte budget for formatted section
/// numbers so callers with a memory limit fail cleanly before allocating
/// oversized numbers.
pub fn make_sections_with_budget(
    blocks: Vec<Block>,
    number: bool,
    base_level: Option<i64>,
    max_depth: usize,
    max_number_bytes: Option<usize>,
) -> Result<Vec<Block>> {
    let mut lowest = None;
    blocks
        .iter()
        .for_each(|block| lowest_level(block, &mut lowest));
    let top_level = lowest.unwrap_or(1);
    let mut state = Sections {
        number,
        top_level,
        shift: base_level.map_or(0, |base| base.saturating_sub(top_level)),
        counters: Vec::new(),
        max_depth,
        max_number_bytes,
    };
    state.sections(blocks, 1)
}

/// Finds the lowest level of each heading in a block, also inside notes.
fn lowest_level(block: &Block, lowest: &mut Option<i64>) {
    let note = |inlines: &[Inline], lowest: &mut Option<i64>| {
        inlines
            .iter()
            .for_each(|inline| lowest_in_inline(inline, lowest));
    };
    match block {
        Block::Header(b) => {
            let (level, _, inlines) = &**b;
            *lowest = Some(lowest.map_or(*level, |current| current.min(*level)));
            note(inlines, lowest);
        }
        Block::Plain(inlines) | Block::Para(inlines) => note(inlines, lowest),
        Block::LineBlock(lines) => lines.iter().for_each(|line| note(line, lowest)),
        Block::BlockQuote(blocks) => {
            blocks.iter().for_each(|b| lowest_level(b, lowest));
        }
        Block::Div(bx) => {
            let (_, blocks) = &**bx;
            blocks.iter().for_each(|b| lowest_level(b, lowest));
        }
        Block::Figure(bx) => {
            let (_, caption, blocks) = &**bx;
            if let Some(short) = &caption.short {
                note(short, lowest);
            }
            caption
                .long
                .iter()
                .chain(blocks)
                .for_each(|b| lowest_level(b, lowest));
        }
        Block::BulletList(items) => {
            items.iter().flatten().for_each(|b| lowest_level(b, lowest));
        }
        Block::OrderedList(bx) => {
            let (_, items) = &**bx;
            items.iter().flatten().for_each(|b| lowest_level(b, lowest));
        }
        Block::DefinitionList(items) => {
            for (term, definitions) in items {
                note(term, lowest);
                definitions
                    .iter()
                    .flatten()
                    .for_each(|b| lowest_level(b, lowest));
            }
        }
        Block::Table(table) => {
            if let Some(short) = &table.caption.short {
                note(short, lowest);
            }
            table
                .caption
                .long
                .iter()
                .for_each(|b| lowest_level(b, lowest));
            let rows = table
                .head
                .rows
                .iter()
                .chain(
                    table
                        .bodies
                        .iter()
                        .flat_map(|body| body.head.iter().chain(&body.body)),
                )
                .chain(&table.foot.rows);
            rows.flat_map(|row| &row.cells)
                .flat_map(|cell| &cell.content)
                .for_each(|b| lowest_level(b, lowest));
        }
        Block::CodeBlock(..) | Block::RawBlock(..) | Block::HorizontalRule => {}
    }
}

fn lowest_in_inline(inline: &Inline, lowest: &mut Option<i64>) {
    use Inline::*;
    match inline {
        Note(blocks) => blocks.iter().for_each(|b| lowest_level(b, lowest)),
        Emph(items)
        | Underline(items)
        | Strong(items)
        | Strikeout(items)
        | Superscript(items)
        | Subscript(items)
        | SmallCaps(items)
        | Quoted(_, items) => {
            items.iter().for_each(|i| lowest_in_inline(i, lowest));
        }
        Link(b) | Image(b) => {
            b.1.iter().for_each(|i| lowest_in_inline(i, lowest));
        }
        Span(b) => {
            b.1.iter().for_each(|i| lowest_in_inline(i, lowest));
        }
        Cite(b) => {
            for citation in &b.0 {
                citation
                    .prefix
                    .iter()
                    .chain(&citation.suffix)
                    .for_each(|i| lowest_in_inline(i, lowest));
            }
            b.1.iter().for_each(|i| lowest_in_inline(i, lowest));
        }
        Str(_) | Space | SoftBreak | LineBreak | Code(..) | Math(..) | RawInline(..) => {}
    }
}

/// The level of the section that a block starts, or `None` for a block
/// that starts no section. A `Div` starts a section when its first block
/// is a heading and no later block of the `Div` starts a section of the
/// same or a lower level.
fn section_level(block: &Block) -> Option<i64> {
    match block {
        Block::Header(b) => {
            let (level, _, _) = &**b;
            Some(*level)
        }
        Block::Div(bx) => {
            let (_, blocks) = &**bx;
            let Some(Block::Header(bx)) = blocks.first() else {
                return None;
            };
            let (level, _, _) = &**bx;
            let closed = blocks
                .iter()
                .skip(1)
                .any(|b| section_level(b).is_some_and(|other| other <= *level));
            (!closed).then_some(*level)
        }
        _ => None,
    }
}

/// An open section: the attributes of its `Div` and its blocks.
struct Open {
    level: i64,
    attr: Attr,
    blocks: Vec<Block>,
}

impl Sections {
    /// Makes the sections of a list of blocks at the nesting level `level`.
    fn sections(&mut self, blocks: Vec<Block>, level: usize) -> Result<Vec<Block>> {
        let mut done = Vec::new();
        let mut open: Vec<Open> = Vec::new();
        for block in blocks {
            let starts = section_level(&block);
            if let Some(starts) = starts {
                while open.last().is_some_and(|section| section.level >= starts) {
                    close(&mut open, &mut done);
                }
            }
            // The level of the list in a `Div` at this position.
            let inner = level + open.len() + 1;
            if inner > self.max_depth && matches!(block, Block::Header(..) | Block::Div(..)) {
                return Err(Error::App(super::text_owned(weavon_ast::join_text!(
                    "the value is nested deeper than the limit of ",
                    self.max_depth,
                    " levels"
                ))));
            }
            let block = match (starts, block) {
                (Some(_), Block::Header(b)) => {
                    let (heading_level, attr, inlines) = *b;
                    let (attr, header) = self.heading(heading_level, attr, inlines)?;
                    open.push(Open {
                        level: heading_level,
                        attr,
                        blocks: vec![header],
                    });
                    continue;
                }
                (Some(_), Block::Div(b)) => {
                    let (attr, blocks) = *b;
                    self.section_div(attr, blocks, inner)?
                }
                (None, Block::Div(b)) => {
                    let (attr, blocks) = *b;
                    Block::div(attr, self.sections(blocks, inner)?)
                }
                (_, other) => other,
            };
            match open.last_mut() {
                Some(section) => section.blocks.push(block),
                None => done.push(block),
            }
        }
        while !open.is_empty() {
            close(&mut open, &mut done);
        }
        Ok(done)
    }

    /// Numbers a heading. Returns the attributes of its section and the
    /// changed heading.
    fn heading(&mut self, level: i64, attr: Attr, inlines: Vec<Inline>) -> Result<(Attr, Block)> {
        let Attr {
            id,
            classes,
            mut attributes,
        } = attr;
        let unnumbered = classes.iter().any(|class| class == "unnumbered");
        if self.number && !unnumbered {
            let number = self.count(level)?;
            if !attributes.iter().any(|(key, _)| key == "number") {
                attributes.insert_at(0, (super::text_from("number"), number));
            }
        }
        let header = Block::header(
            level.saturating_add(self.shift),
            Attr {
                id: Text::default(),
                classes: classes.clone(),
                attributes: attributes.clone(),
            },
            inlines,
        );
        let mut section_classes = vec![super::text_from("section")];
        section_classes.extend(classes);
        let section = Attr {
            id,
            classes: section_classes,
            attributes,
        };
        Ok((section, header))
    }

    /// Adds one to the counter of a level and returns the section number.
    fn count(&mut self, level: i64) -> Result<Text> {
        use std::fmt::Write as _;

        let diff = (i128::from(level) - i128::from(self.top_level)).max(0) as u128;
        let Ok(index) = usize::try_from(diff) else {
            return Err(Error::App(super::text_from("not enough memory")));
        };
        while self.counters.last().is_some_and(|&(idx, _)| idx > index) {
            self.counters.pop();
        }
        match self.counters.last_mut() {
            Some((idx, value)) if *idx == index => {
                *value = value.saturating_add(1);
            }
            _ => {
                self.counters.push((index, 1));
            }
        }
        let mut byte_len = index
            .checked_mul(2)
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| Error::App(super::text_from("not enough memory")))?;
        for &(_, value) in &self.counters {
            let extra = decimal_digits(value).saturating_sub(1);
            byte_len = byte_len
                .checked_add(extra)
                .ok_or_else(|| Error::App(super::text_from("not enough memory")))?;
        }
        if let Some(remaining) = self.max_number_bytes.as_mut() {
            if byte_len > *remaining {
                return Err(Error::App(super::text_from("not enough memory")));
            }
            *remaining -= byte_len;
        }
        let mut out = String::new();
        out.try_reserve_exact(byte_len)
            .map_err(|_| Error::App(super::text_from("not enough memory")))?;
        let mut cursor = 0usize;
        for &(idx, value) in &self.counters {
            while cursor < idx {
                if cursor > 0 {
                    out.push('.');
                }
                out.push('0');
                cursor += 1;
            }
            if cursor > 0 {
                out.push('.');
            }
            let _ = write!(out, "{value}");
            cursor += 1;
        }
        Ok(super::text_owned(out))
    }

    /// Makes the section of a `Div` that starts with a heading.
    /// `inner` is the nesting level of the blocks of the `Div`.
    fn section_div(&mut self, outer: Attr, blocks: Vec<Block>, inner: usize) -> Result<Block> {
        let mut blocks = blocks.into_iter();
        let Some(Block::Header(b)) = blocks.next() else {
            return Ok(Block::div(outer, blocks.collect()));
        };
        let (level, attr, inlines) = *b;
        let heading_id = attr.id.clone();
        let (mut section, mut header) = self.heading(level, attr, inlines)?;
        if !outer.id.is_empty() {
            section.id = outer.id;
            if let Block::Header(b) = &mut header {
                let (_, header_attr, _) = &mut **b;
                header_attr.id = heading_id;
            }
        }
        for class in outer.classes {
            if !section.classes.contains(&class) {
                section.classes.push(class);
            }
        }
        let mut attributes: Vec<(Text, Text)> = outer
            .attributes
            .into_iter()
            .filter(|(key, _)| !section.attributes.iter().any(|(k, _)| k == key))
            .collect();
        attributes.append(&mut section.attributes);
        section.attributes = attributes;
        let mut content = vec![header];
        content.extend(self.sections(blocks.collect(), inner)?);
        Ok(Block::div(section, content))
    }
}

/// Closes the innermost open section and puts its `Div` into the section
/// around it, or into `done`.
fn close(open: &mut Vec<Open>, done: &mut Vec<Block>) {
    let Some(section) = open.pop() else {
        return;
    };
    let div = Block::div(section.attr, section.blocks);
    match open.last_mut() {
        Some(parent) => parent.blocks.push(div),
        None => done.push(div),
    }
}

/// Returns the number of ASCII decimal digits in `n`.
fn decimal_digits(mut n: u64) -> usize {
    let mut digits = 1;
    while n >= 10 {
        n /= 10;
        digits += 1;
    }
    digits
}
