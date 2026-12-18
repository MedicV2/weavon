//! The bottom-up and top-down passes over lists of inlines and blocks.

use super::*;

/// One pass of a typewise walk over an inline list at `level`: first the
/// children of each element, then the element callback, then `Inlines`.
pub(super) fn bottom_up_inlines(
    cx: &Cx,
    filter: &Filter,
    pass: Pass,
    items: &[SInline],
    level: usize,
) -> Peek<Option<Vec<SInline>>> {
    enter_level(cx, level)?;
    let mut out: Option<Vec<SInline>> = None;
    for (idx, inline) in items.iter().enumerate() {
        let walked = walk_inline_children(
            cx,
            inline,
            level + 1,
            &mut |c, l| bottom_up_inlines(cx, filter, pass, c, l),
            &mut |c, l| bottom_up_blocks(cx, filter, pass, c, l),
        )?;
        let current = walked.as_ref().unwrap_or(inline);
        let callback = match pass {
            Pass::InlineElements => filter.for_inline(current),
            _ => None,
        };
        match callback {
            Some(function) => match splice_inline(cx, function, current)?.0 {
                SpliceResult::Unchanged => {
                    if let Some(changed) = walked {
                        let vec = out.get_or_insert_with(|| {
                            let mut v = Vec::with_capacity(items.len());
                            v.extend_from_slice(items.at(..idx));
                            v
                        });
                        vec.push(changed);
                    } else if let Some(vec) = out.as_mut() {
                        vec.push(inline.clone());
                    }
                }
                SpliceResult::Replaced(new) => {
                    check_inlines_at(cx, &new, level)?;
                    let vec = out.get_or_insert_with(|| {
                        let mut v = Vec::with_capacity(items.len());
                        v.extend_from_slice(items.at(..idx));
                        v
                    });
                    vec.extend(new);
                }
            },
            None => {
                if let Some(changed) = walked {
                    let vec = out.get_or_insert_with(|| {
                        let mut v = Vec::with_capacity(items.len());
                        v.extend_from_slice(items.at(..idx));
                        v
                    });
                    vec.push(changed);
                } else if let Some(vec) = out.as_mut() {
                    vec.push(inline.clone());
                }
            }
        }
    }
    if pass == Pass::InlineLists
        && let Some(function) = filter.function("Inlines")
    {
        let slice = out.as_deref().unwrap_or(items);
        if let (Some(replaced), _) = apply_to_inlines(cx, function, slice, level)? {
            out = Some(replaced);
        }
    }
    Ok(out)
}

/// One pass of a typewise walk over a block list at `level`: first the
/// children of each element, then the element callback, then `Blocks`.
pub(super) fn bottom_up_blocks(
    cx: &Cx,
    filter: &Filter,
    pass: Pass,
    items: &[SBlock],
    level: usize,
) -> Peek<Option<Vec<SBlock>>> {
    enter_level(cx, level)?;
    let mut out: Option<Vec<SBlock>> = None;
    for (idx, block) in items.iter().enumerate() {
        let walked = walk_block_children(
            cx,
            block,
            level + 1,
            &mut |c, l| bottom_up_inlines(cx, filter, pass, c, l),
            &mut |c, l| bottom_up_blocks(cx, filter, pass, c, l),
        )?;
        let current = walked.as_ref().unwrap_or(block);
        let callback = match pass {
            Pass::BlockElements => filter.for_block(current),
            _ => None,
        };
        match callback {
            Some(function) => match splice_block(cx, function, current)?.0 {
                SpliceResult::Unchanged => {
                    if let Some(changed) = walked {
                        let vec = out.get_or_insert_with(|| {
                            let mut v = Vec::with_capacity(items.len());
                            v.extend_from_slice(items.at(..idx));
                            v
                        });
                        vec.push(changed);
                    } else if let Some(vec) = out.as_mut() {
                        vec.push(block.clone());
                    }
                }
                SpliceResult::Replaced(new) => {
                    check_blocks_at(cx, &new, level)?;
                    let vec = out.get_or_insert_with(|| {
                        let mut v = Vec::with_capacity(items.len());
                        v.extend_from_slice(items.at(..idx));
                        v
                    });
                    vec.extend(new);
                }
            },
            None => {
                if let Some(changed) = walked {
                    let vec = out.get_or_insert_with(|| {
                        let mut v = Vec::with_capacity(items.len());
                        v.extend_from_slice(items.at(..idx));
                        v
                    });
                    vec.push(changed);
                } else if let Some(vec) = out.as_mut() {
                    vec.push(block.clone());
                }
            }
        }
    }
    if pass == Pass::BlockLists
        && let Some(function) = filter.function("Blocks")
    {
        let slice = out.as_deref().unwrap_or(items);
        if let (Some(replaced), _) = apply_to_blocks(cx, function, slice, level)? {
            out = Some(replaced);
        }
    }
    Ok(out)
}

/// A topdown walk over an inline list at `level`: `Inlines`, then for each
/// element its callback and the walk of its children.
pub(super) fn top_down_inlines(
    cx: &Cx,
    filter: &Filter,
    items: &[SInline],
    level: usize,
) -> Peek<Option<Vec<SInline>>> {
    enter_level(cx, level)?;
    let mut replaced_list: Option<Vec<SInline>> = None;
    if let Some(function) = filter.function("Inlines") {
        let (replaced, descend) = apply_to_inlines(cx, function, items, level)?;
        if !descend {
            return Ok(replaced);
        }
        replaced_list = replaced;
    }
    let active = replaced_list.as_deref().unwrap_or(items);
    let mut out: Option<Vec<SInline>> = None;
    for (idx, inline) in active.iter().enumerate() {
        let (spliced, descend) = match filter.for_inline(inline) {
            Some(function) => splice_inline(cx, function, inline)?,
            None => (SpliceResult::Unchanged, true),
        };
        match spliced {
            SpliceResult::Unchanged => {
                let walked = if descend {
                    walk_inline_children(
                        cx,
                        inline,
                        level + 1,
                        &mut |c, l| top_down_inlines(cx, filter, c, l),
                        &mut |c, l| top_down_blocks(cx, filter, c, l),
                    )?
                } else {
                    None
                };
                if let Some(changed) = walked {
                    check_inline_at(cx, &changed, level)?;
                    let vec = out.get_or_insert_with(|| {
                        let mut v = Vec::with_capacity(active.len());
                        v.extend_from_slice(active.at(..idx));
                        v
                    });
                    vec.push(changed);
                } else if let Some(vec) = out.as_mut() {
                    vec.push(inline.clone());
                }
            }
            SpliceResult::Replaced(mut new) => {
                if descend {
                    for item in &mut new {
                        if let Some(changed) = walk_inline_children(
                            cx,
                            item,
                            level + 1,
                            &mut |c, l| top_down_inlines(cx, filter, c, l),
                            &mut |c, l| top_down_blocks(cx, filter, c, l),
                        )? {
                            *item = changed;
                        }
                    }
                }
                check_inlines_at(cx, &new, level)?;
                let vec = out.get_or_insert_with(|| {
                    let mut v = Vec::with_capacity(active.len());
                    v.extend_from_slice(active.at(..idx));
                    v
                });
                vec.extend(new);
            }
        }
    }
    Ok(out.or(replaced_list))
}

/// A topdown walk over a block list at `level`: `Blocks`, then for each
/// element its callback and the walk of its children.
pub(super) fn top_down_blocks(
    cx: &Cx,
    filter: &Filter,
    items: &[SBlock],
    level: usize,
) -> Peek<Option<Vec<SBlock>>> {
    enter_level(cx, level)?;
    let mut replaced_list: Option<Vec<SBlock>> = None;
    if let Some(function) = filter.function("Blocks") {
        let (replaced, descend) = apply_to_blocks(cx, function, items, level)?;
        if !descend {
            return Ok(replaced);
        }
        replaced_list = replaced;
    }
    let active = replaced_list.as_deref().unwrap_or(items);
    let mut out: Option<Vec<SBlock>> = None;
    for (idx, block) in active.iter().enumerate() {
        let (spliced, descend) = match filter.for_block(block) {
            Some(function) => splice_block(cx, function, block)?,
            None => (SpliceResult::Unchanged, true),
        };
        match spliced {
            SpliceResult::Unchanged => {
                let walked = if descend {
                    walk_block_children(
                        cx,
                        block,
                        level + 1,
                        &mut |c, l| top_down_inlines(cx, filter, c, l),
                        &mut |c, l| top_down_blocks(cx, filter, c, l),
                    )?
                } else {
                    None
                };
                if let Some(changed) = walked {
                    check_block_at(cx, &changed, level)?;
                    let vec = out.get_or_insert_with(|| {
                        let mut v = Vec::with_capacity(active.len());
                        v.extend_from_slice(active.at(..idx));
                        v
                    });
                    vec.push(changed);
                } else if let Some(vec) = out.as_mut() {
                    vec.push(block.clone());
                }
            }
            SpliceResult::Replaced(mut new) => {
                if descend {
                    for item in &mut new {
                        if let Some(changed) = walk_block_children(
                            cx,
                            item,
                            level + 1,
                            &mut |c, l| top_down_inlines(cx, filter, c, l),
                            &mut |c, l| top_down_blocks(cx, filter, c, l),
                        )? {
                            *item = changed;
                        }
                    }
                }
                check_blocks_at(cx, &new, level)?;
                let vec = out.get_or_insert_with(|| {
                    let mut v = Vec::with_capacity(active.len());
                    v.extend_from_slice(active.at(..idx));
                    v
                });
                vec.extend(new);
            }
        }
    }
    Ok(out.or(replaced_list))
}
