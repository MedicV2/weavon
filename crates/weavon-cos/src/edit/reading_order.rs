use std::collections::{BTreeMap, BTreeSet};

use crate::doc::CosDoc;
use crate::error::{CosError, Result};
use crate::incremental::IncrementalWriter;
use crate::limits::Limit;
use crate::object::{Dict, Indirect, ObjRef, Object};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Span {
    first: usize,
    last: usize,
}

struct Kid {
    value: Object,
    span: Option<Span>,
    changed: bool,
}

impl Kid {
    fn leaf(value: Object, rank: Option<usize>) -> Self {
        Self {
            value,
            span: rank.map(|i| Span { first: i, last: i }),
            changed: false,
        }
    }
}

enum Step {
    Visit(Object, Option<usize>, usize),
    Element(Dict),
    Array(usize),
    Reference(ObjRef, ObjRef),
}

pub(super) fn reorder(
    doc: &CosDoc<'_>,
    writer: &mut IncrementalWriter<'_, '_>,
    tree: &Object,
    ranks: &BTreeMap<ObjRef, usize>,
) -> Result<()> {
    let mut pending = vec![Step::Visit(tree.clone(), None, 0)];
    let mut seen = BTreeSet::new();
    let mut kids = Vec::new();
    let mut remaining = doc.limits().max_entries;
    while let Some(step) = pending.pop() {
        doc.limits().check()?;
        match step {
            Step::Visit(value, page, depth) => {
                if depth > doc.limits().max_depth {
                    return Err(CosError::Limit(Limit::Depth));
                }
                match value {
                    Object::Ref(r) => {
                        if !seen.insert(r) {
                            kids.push(Kid::leaf(value, None));
                            continue;
                        }
                        let (Some(holder), Indirect::Object(item)) =
                            doc.resolve_with_holder(&value)?
                        else {
                            kids.push(Kid::leaf(value, None));
                            continue;
                        };
                        pending.push(Step::Reference(r, holder));
                        pending.push(Step::Visit(item, page, depth));
                    }
                    Object::Array(items) => {
                        remaining = remaining
                            .checked_sub(items.len())
                            .ok_or(CosError::Limit(Limit::Entries))?;
                        pending.push(Step::Array(items.len()));
                        pending.extend(
                            items
                                .into_iter()
                                .rev()
                                .map(|item| Step::Visit(item, page, depth)),
                        );
                    }
                    Object::Dict(mut dict) => {
                        remaining = remaining
                            .checked_sub(dict.len())
                            .ok_or(CosError::Limit(Limit::Entries))?;
                        let rank = match dict.get_ref(b"Pg") {
                            Some(r) => ranks.get(&r).copied(),
                            None => page,
                        };
                        if (depth == 0 || dict.get(b"S").is_some())
                            && let Some(child) = dict.remove(b"K")
                        {
                            pending.push(Step::Element(dict));
                            pending.push(Step::Visit(child, rank, depth + 1));
                        } else {
                            kids.push(Kid::leaf(Object::Dict(dict), rank));
                        }
                    }
                    Object::Int(_) => kids.push(Kid::leaf(value, page)),
                    _ => kids.push(Kid::leaf(value, None)),
                }
            }
            Step::Array(len) => {
                let items = kids.split_off(kids.len() - len);
                kids.push(ordered(items));
            }
            Step::Element(mut dict) => {
                let kid = kids
                    .last_mut()
                    .ok_or(CosError::Invalid("missing structure child"))?;
                dict.insert("K", std::mem::replace(&mut kid.value, Object::Null));
                kid.value = Object::Dict(dict);
            }
            Step::Reference(original, holder) => {
                let kid = kids
                    .last_mut()
                    .ok_or(CosError::Invalid("missing structure child"))?;
                if kid.changed && matches!(kid.value, Object::Array(_)) {
                    continue;
                }
                let value = std::mem::replace(&mut kid.value, Object::Ref(original));
                if kid.changed {
                    writer.set_object(holder, value);
                    kid.changed = false;
                }
            }
        }
    }
    if let Some(kid) = kids.pop()
        && kid.changed
        && let Some(root) = doc.root()
    {
        let mut catalog = doc.catalog()?;
        catalog.insert("StructTreeRoot", kid.value);
        writer.set_object(root, Object::Dict(catalog));
    }
    Ok(())
}

fn page_order(items: &[Kid]) -> Option<(Span, Vec<usize>)> {
    let mut order = items
        .iter()
        .enumerate()
        .map(|(i, kid)| Some((kid.span?, i)))
        .collect::<Option<Vec<_>>>()?;
    order.sort_unstable();
    for pair in order.windows(2) {
        let (left, i) = pair[0];
        let (right, j) = pair[1];
        if left.last > right.first || (left.last == right.first && i > j) {
            return None;
        }
    }
    let span = Span {
        first: order.first()?.0.first,
        last: order.last()?.0.last,
    };
    Some((span, order.into_iter().map(|(_, i)| i).collect()))
}

fn ordered(mut items: Vec<Kid>) -> Kid {
    let mut changed = items.iter().any(|kid| kid.changed);
    let (span, values) = if let Some((span, order)) = page_order(&items) {
        changed |= !order.is_sorted();
        let values = order
            .into_iter()
            .map(|i| std::mem::replace(&mut items[i].value, Object::Null))
            .collect();
        (Some(span), values)
    } else {
        (None, items.into_iter().map(|kid| kid.value).collect())
    };
    Kid {
        value: Object::Array(values),
        span,
        changed,
    }
}
