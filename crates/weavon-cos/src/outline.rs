//! The outline of a merged file (ISO 32000-1, 12.3.3).

use std::collections::BTreeSet;

use crate::error::{CosError, Result};
use crate::limits::{CosLimits, Limit};
use crate::object::{Dict, Indirect, Name, ObjRef, Object};
use crate::rewrite::{Copier, Source};

const LINKS: [&str; 6] = ["Parent", "Prev", "Next", "First", "Last", "Count"];

pub(crate) struct Outline<'a, 's> {
    root: ObjRef,
    top: Vec<Item<'a, 's>>,
}

struct Item<'a, 's> {
    source: Source<'a, 's>,
    dict: Dict,
    open: bool,
    to: ObjRef,
    kids: Vec<Item<'a, 's>>,
}

impl<'a, 's> Outline<'a, 's> {
    pub(crate) fn plan(
        copier: &mut Copier<'a, 's>,
        sources: &[Source<'a, 's>],
        limits: &CosLimits,
    ) -> Result<Option<Self>> {
        let mut top = Vec::new();
        let mut old_roots = Vec::new();
        for &source in sources {
            let Some(old_root) = source.doc.catalog()?.get(b"Outlines").cloned() else {
                continue;
            };
            let Indirect::Object(Object::Dict(root)) = source.doc.resolve(&old_root)? else {
                continue;
            };
            let mut read = Read {
                copier: &mut *copier,
                source,
                limits,
                seen: BTreeSet::new(),
            };
            top.extend(read.level(root.get_ref(b"First"), 0)?);
            if let Object::Ref(old_root) = old_root {
                old_roots.push((source, old_root));
            }
        }
        if top.is_empty() {
            return Ok(None);
        }
        let root = copier.reserve()?;
        for (source, old_root) in old_roots {
            copier.redirect(source, old_root, Object::Ref(root));
        }
        Ok(Some(Outline { root, top }))
    }

    pub(crate) fn write(self, copier: &mut Copier<'a, 's>) -> Result<ObjRef> {
        let visible = write_level(copier, &self.top, self.root)?;
        let mut root = Dict::new();
        root.insert("Type", Object::Name(Name::from("Outlines")));
        if let (Some(first), Some(last)) = (self.top.first(), self.top.last()) {
            root.insert("First", Object::Ref(first.to));
            root.insert("Last", Object::Ref(last.to));
        }
        root.insert("Count", Object::Int(visible));
        copier.put(self.root, &Object::Dict(root))?;
        Ok(self.root)
    }
}

struct Read<'c, 'a, 's> {
    copier: &'c mut Copier<'a, 's>,
    source: Source<'a, 's>,
    limits: &'c CosLimits,
    seen: BTreeSet<ObjRef>,
}

impl<'a, 's> Read<'_, 'a, 's> {
    fn level(&mut self, first: Option<ObjRef>, depth: usize) -> Result<Vec<Item<'a, 's>>> {
        if depth >= self.limits.max_depth {
            return Err(CosError::Limit(Limit::Depth));
        }
        let mut level = Vec::new();
        let mut next = first;
        while let Some(from) = next {
            self.limits.check()?;
            if !self.seen.insert(from) {
                return Err(CosError::Cycle(from));
            }
            let Indirect::Object(Object::Dict(mut dict)) = self.source.doc.get_object(from)? else {
                return Err(CosError::malformed(
                    0,
                    "an outline item is not a dictionary",
                ));
            };
            next = dict.get_ref(b"Next");
            let first_kid = dict.get_ref(b"First");
            let open = dict.get_int(b"Count").is_some_and(|count| count > 0);
            for key in LINKS {
                dict.remove(key.as_bytes());
            }
            let to = self.copier.reserve()?;
            self.copier.redirect(self.source, from, Object::Ref(to));
            let kids = self.level(first_kid, depth + 1)?;
            level.push(Item {
                source: self.source,
                dict,
                open,
                to,
                kids,
            });
        }
        Ok(level)
    }
}

/// Returns the number of visible items of `level`. That number is each item
/// and the visible items under each open item, as the `/Count` of an
/// outline item counts them (ISO 32000-1, Table 152 and Table 153).
fn write_level<'a, 's>(
    copier: &mut Copier<'a, 's>,
    level: &[Item<'a, 's>],
    parent: ObjRef,
) -> Result<i64> {
    let mut visible: i64 = 0;
    for (at, item) in level.iter().enumerate() {
        let below = write_level(copier, &item.kids, item.to)?;
        let mut dict = copier.remap_dict(item.source, &item.dict)?;
        dict.insert("Parent", Object::Ref(parent));
        if let Some(prev) = at.checked_sub(1).and_then(|prev| level.get(prev)) {
            dict.insert("Prev", Object::Ref(prev.to));
        }
        if let Some(next) = level.get(at + 1) {
            dict.insert("Next", Object::Ref(next.to));
        }
        if let (Some(first), Some(last)) = (item.kids.first(), item.kids.last()) {
            dict.insert("First", Object::Ref(first.to));
            dict.insert("Last", Object::Ref(last.to));
            let count = if item.open { below } else { -below };
            dict.insert("Count", Object::Int(count));
        }
        copier.put(item.to, &Object::Dict(dict))?;
        let shown = if item.open { below } else { 0 };
        visible = visible.saturating_add(shown).saturating_add(1);
    }
    Ok(visible)
}
