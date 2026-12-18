//! Cold HTML post-processing helpers: `<main>` extraction, non-canonical tag
//! canonicalization, footnote resolution, and heading-owner assignment.

use std::collections::HashMap;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::walk::walk_inlines_mut;
use weavon_ast::{Block, Format, Inline, Text};
use weavon_core::{LogMessage, SourcePos};
use weavon_tagsoup::{CompactKind, CompactTokens};

/// Format name of the placeholder `RawInline` emitted for footnote references.
pub const NOTE_REF_FORMAT: &str = "\u{0}weavon-noteref";

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    /// Step counter for `without_owner` path compression tests.
    pub static OWNER_STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Returns the main content of the document. When the tree has `Div`
/// elements with the role `main`, Pandoc keeps only them: the content of one
/// such element that has no identifier and no class, or the elements.
pub fn main_content(mut blocks: Vec<Block>) -> Vec<Block> {
    let mut mains: Vec<Block> = Vec::new();
    take_mains(&mut blocks, &mut mains);
    match mains.len() {
        0 => blocks,
        1 => match mains.pop() {
            Some(Block::Div(b)) if b.0.id.is_empty() && b.0.classes.is_empty() => b.1,
            Some(main) => vec![main],
            None => blocks,
        },
        _ => mains,
    }
}

/// Moves each outermost `Div` with the role `main` out of `blocks`, in
/// document order. The depth of the tree is below the nesting limit.
fn take_mains(blocks: &mut [Block], mains: &mut Vec<Block>) {
    for block in blocks {
        if matches!(block, Block::Div(b) if b.0.get("role") == Some("main")) {
            mains.push(std::mem::replace(block, Block::HorizontalRule));
            continue;
        }
        match block {
            Block::BlockQuote(inner) => take_mains(inner, mains),
            Block::Div(b) => {
                let (_, inner) = &mut **b;
                take_mains(inner, mains)
            }
            Block::Figure(b) => {
                let (_, caption, inner) = &mut **b;
                take_mains(&mut caption.long, mains);
                take_mains(inner, mains);
            }
            Block::BulletList(items) => {
                for item in items {
                    take_mains(item, mains);
                }
            }
            Block::OrderedList(b) => {
                let (_, items) = &mut **b;
                for item in items {
                    take_mains(item, mains);
                }
            }
            Block::DefinitionList(items) => {
                for definition in items.iter_mut().flat_map(|(_, definitions)| definitions) {
                    take_mains(definition, mains);
                }
            }
            Block::Table(table) => {
                take_mains(&mut table.caption.long, mains);
                let bodies = table.bodies.iter_mut();
                let rows = table
                    .head
                    .rows
                    .iter_mut()
                    .chain(bodies.flat_map(|body| body.head.iter_mut().chain(body.body.iter_mut())))
                    .chain(table.foot.rows.iter_mut());
                for cell in rows.flat_map(|row| row.cells.iter_mut()) {
                    take_mains(&mut cell.content, mains);
                }
            }
            _ => {}
        }
    }
}

/// Makes the names of tags and attributes canonical, as Pandoc does: lower
/// case, a declaration name in upper case, and no namespace prefix on a tag.
pub fn canonicalize_compact(input: &str, tokens: &mut CompactTokens) {
    // The simple lower case of Unicode, as `toLower` of Haskell. U+0130 is
    // the one letter whose full lower case has two characters.
    let lower = |text: &str| -> String {
        text.chars()
            .map(|c| {
                let mut lowered = c.to_lowercase();
                match (lowered.next(), lowered.next()) {
                    (Some(single), None) => single,
                    _ if c == '\u{130}' => 'i',
                    _ => c,
                }
            })
            .collect()
    };
    let canonical = |text: &str| text.bytes().all(|b| b < 128 && !b.is_ascii_uppercase());
    let canonical_tag = |name: &str| {
        name.bytes()
            .all(|b| b < 128 && !b.is_ascii_uppercase() && b != b':')
    };
    let tok_len = tokens.tokens.len();
    for i in 0..tok_len {
        let tok = tokens.tokens.copy_at(i);
        match tok.kind() {
            CompactKind::Open => {
                let name = tokens.resolve(input, tok.text);
                if let Some(declaration) = name.strip_prefix('!') {
                    if !declaration
                        .bytes()
                        .all(|b| b.is_ascii() && !b.is_ascii_lowercase())
                    {
                        let upper = weavon_ast::join_text!("!", declaration.to_uppercase());
                        tokens.tokens[i].text = tokens.push_arena(&upper);
                    }
                } else {
                    if !canonical_tag(name) {
                        let lowered = lower(name);
                        let target = match lowered.rsplit_once(':') {
                            Some((_, local)) => local,
                            None => lowered.as_str(),
                        };
                        tokens.tokens[i].text = tokens.push_arena(target);
                    }
                    let range = tok.attr_range().as_range();
                    for j in range {
                        if let Some(attr) = tokens.attrs.get(j).copied() {
                            let key = tokens.resolve(input, attr.key);
                            if !canonical(key) {
                                let lowered = lower(key);
                                tokens.attrs[j].key = tokens.push_arena(&lowered);
                            }
                        }
                    }
                }
            }
            CompactKind::Close => {
                let name = tokens.resolve(input, tok.text);
                if !canonical_tag(name) {
                    let lowered = lower(name);
                    let target = match lowered.rsplit_once(':') {
                        Some((_, local)) => local,
                        None => lowered.as_str(),
                    };
                    tokens.tokens[i].text = tokens.push_arena(target);
                }
            }
            CompactKind::Text | CompactKind::Comment => {}
        }
    }
}

/// Puts the content of each note at its reference.
pub fn resolve_notes(
    blocks: &mut Vec<Block>,
    notes: Vec<(Text, Vec<Block>, std::ops::Range<usize>)>,
    position: &dyn Fn(usize) -> SourcePos,
    missing: &mut Vec<(usize, LogMessage)>,
) {
    let mut table: HashMap<Text, Vec<Block>> = HashMap::new();
    for (id, mut content, _) in notes {
        // A note is not read a second time, so a reference inside a note is empty.
        walk_inlines_mut(&mut content, |inline| {
            if matches!(inline, Inline::RawInline(b) if b.0.0 == NOTE_REF_FORMAT) {
                *inline = Inline::Note(Vec::new());
            }
        });
        // The last note with an identifier wins.
        table.insert(id, content);
    }
    walk_inlines_mut(blocks, |inline| {
        let Inline::RawInline(b) = inline else {
            return;
        };
        let (Format(format), reference) = &**b;
        if format != NOTE_REF_FORMAT {
            return;
        }
        let (id, index) = reference
            .split_once('\u{0}')
            .unwrap_or((reference.as_str(), ""));
        let content = match table.get(id) {
            Some(content) => content.clone(),
            None => {
                let index = index.parse::<usize>().unwrap_or(0);
                missing.push((
                    index,
                    LogMessage::ReferenceNotFound(weavon_ast::Text::new(id), position(index)),
                ));
                Vec::new()
            }
        };
        *inline = Inline::Note(content);
    });
}

/// The container of each of `count` headings: `None` for the document,
/// `Some(k + 1)` for the note with the k-th heading range. The first range
/// that holds a heading owns it: a note inside a note comes first. A range
/// that reaches past the headings owns none. Each heading gets its owner
/// once, so nested ranges do not visit it again.
pub fn heading_owners(
    count: usize,
    ranges: impl Iterator<Item = std::ops::Range<usize>>,
) -> Vec<Option<usize>> {
    let mut owner = vec![None; count];
    // `next[i]` leads to the first heading at or after `i` without an owner.
    let mut next: Vec<usize> = (0..=count).collect();
    for (index, range) in ranges.enumerate() {
        if range.start > range.end || range.end > count {
            continue;
        }
        let mut at = without_owner(&mut next, range.start);
        while at < range.end.min(count) {
            if let Some(slot) = owner.get_mut(at) {
                *slot = Some(index + 1);
            }
            if let Some(slot) = next.get_mut(at) {
                *slot = at + 1;
            }
            at = without_owner(&mut next, at + 1);
        }
    }
    owner
}

/// Follows `next` from `at` to an index that leads to itself, and makes
/// each index of the path lead there directly.
fn without_owner(next: &mut [usize], at: usize) -> usize {
    let mut root = at;
    while let Some(&step) = next.get(root).filter(|step| **step != root) {
        #[cfg(any(test, feature = "test-hooks"))]
        OWNER_STEPS.with(|steps| steps.set(steps.get() + 1));
        root = step;
    }
    let mut at = at;
    while at != root {
        let Some(slot) = next.get_mut(at) else { break };
        at = std::mem::replace(slot, root);
    }
    root
}
