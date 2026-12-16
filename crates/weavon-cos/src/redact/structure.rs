use std::collections::{BTreeMap, BTreeSet};

use crate::error::{CosError, Result};
use crate::limits::Limit;
use crate::object::{Dict, ObjRef, Object};
use crate::overlay::Overlay;

/// A marked-content sequence: the page or the stream that holds it, and its
/// marked-content ID (ISO 32000-1, 14.7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Span {
    pub(crate) owner: ObjRef,
    pub(crate) mcid: i64,
}

pub(crate) struct Removed<'r> {
    pub(crate) annotations: &'r BTreeSet<ObjRef>,
    pub(crate) lost_spans: &'r BTreeSet<Span>,
    pub(crate) copies: &'r BTreeMap<ObjRef, ObjRef>,
}

/// The entries of a structure element or of a property list that hold text
/// about its content (ISO 32000-1, 14.9.3 to 14.9.5).
pub(crate) const TEXT_KEYS: [&[u8]; 3] = [b"ActualText", b"Alt", b"E"];

struct Pruned<T> {
    kept: Option<T>,
    lost_glyphs: bool,
}

impl<T> Pruned<T> {
    fn same(kept: T) -> Self {
        Pruned {
            kept: Some(kept),
            lost_glyphs: false,
        }
    }
}

pub(crate) fn redact_structure(overlay: &mut Overlay<'_, '_>, removed: &Removed) -> Result<u64> {
    let root = overlay.root()?;
    let catalog = overlay.dict(Some(&Object::Ref(root)))?.unwrap_or_default();
    let Some(Object::Ref(tree)) = catalog.get(b"StructTreeRoot").cloned() else {
        return Ok(0);
    };
    let Some(mut dict) = overlay.dict(Some(&Object::Ref(tree)))? else {
        return Ok(0);
    };
    let mut pass = Pass {
        removed,
        seen: BTreeSet::from([tree]),
        texts: 0,
    };
    if let Some(kids) = dict.get(b"K").cloned() {
        let pruned = pass.kids(overlay, &kids, None, 1)?;
        if pruned.kept.as_ref() != Some(&kids) {
            match pruned.kept {
                Some(kept) => dict.insert("K", kept),
                None => dict.remove(b"K"),
            };
            overlay.set_object(tree, Object::Dict(dict));
        }
    }
    Ok(pass.texts)
}

struct Pass<'p, 'r> {
    removed: &'p Removed<'r>,
    seen: BTreeSet<ObjRef>,
    texts: u64,
}

impl Pass<'_, '_> {
    fn kids(
        &mut self,
        overlay: &mut Overlay<'_, '_>,
        value: &Object,
        page: Option<ObjRef>,
        depth: usize,
    ) -> Result<Pruned<Object>> {
        if let Object::Ref(r) = value
            && let Some(items) = overlay.array(Some(value))?
        {
            if !self.seen.insert(*r) {
                return Ok(Pruned::same(value.clone()));
            }
            let items = Object::Array(items);
            let pruned = self.kids(overlay, &items, page, depth + 1)?;
            if let Some(kept) = &pruned.kept
                && *kept != items
            {
                overlay.set_object(*r, kept.clone());
            }
            return Ok(Pruned {
                kept: pruned.kept.map(|_| value.clone()),
                ..pruned
            });
        }
        let Object::Array(items) = value else {
            return self.kid(overlay, value, page, depth);
        };
        let mut kept = Vec::with_capacity(items.len());
        let mut lost_glyphs = false;
        for item in items {
            let pruned = self.kid(overlay, item, page, depth)?;
            kept.extend(pruned.kept);
            lost_glyphs |= pruned.lost_glyphs;
        }
        Ok(Pruned {
            kept: (!kept.is_empty()).then_some(Object::Array(kept)),
            lost_glyphs,
        })
    }

    fn kid(
        &mut self,
        overlay: &mut Overlay<'_, '_>,
        kid: &Object,
        page: Option<ObjRef>,
        depth: usize,
    ) -> Result<Pruned<Object>> {
        overlay.limits().check()?;
        if depth > overlay.limits().max_depth {
            return Err(CosError::Limit(Limit::Depth));
        }
        match kid {
            Object::Int(mcid) => Ok(Pruned {
                kept: Some(kid.clone()),
                lost_glyphs: page.is_some_and(|owner| {
                    self.removed
                        .lost_spans
                        .contains(&Span { owner, mcid: *mcid })
                }),
            }),
            Object::Dict(dict) => {
                let pruned = self.dict(overlay, dict.clone(), page, depth)?;
                Ok(Pruned {
                    kept: pruned.kept.map(Object::Dict),
                    lost_glyphs: pruned.lost_glyphs,
                })
            }
            Object::Ref(r) => {
                if !self.seen.insert(*r) {
                    return Ok(Pruned::same(kid.clone()));
                }
                let Some(dict) = overlay.dict(Some(kid))? else {
                    return Ok(Pruned::same(kid.clone()));
                };
                let pruned = self.dict(overlay, dict.clone(), page, depth)?;
                if let Some(kept) = &pruned.kept
                    && *kept != dict
                {
                    overlay.set_object(*r, Object::Dict(kept.clone()));
                }
                Ok(Pruned {
                    kept: pruned.kept.map(|_| kid.clone()),
                    lost_glyphs: pruned.lost_glyphs,
                })
            }
            _ => Ok(Pruned::same(kid.clone())),
        }
    }

    fn dict(
        &mut self,
        overlay: &mut Overlay<'_, '_>,
        mut dict: Dict,
        page: Option<ObjRef>,
        depth: usize,
    ) -> Result<Pruned<Dict>> {
        let element = dict.get(b"S").is_some();
        if !element && dict.get(b"Obj").is_some() {
            let gone = dict
                .get_ref(b"Obj")
                .is_some_and(|r| self.removed.annotations.contains(&r));
            return Ok(Pruned {
                kept: (!gone).then_some(dict),
                lost_glyphs: gone,
            });
        }
        if !element && dict.get(b"MCID").is_some() {
            let stream = dict.get_ref(b"Stm");
            let owner = stream.or(dict.get_ref(b"Pg")).or(page);
            let lost_glyphs = owner
                .zip(dict.get_int(b"MCID"))
                .is_some_and(|(owner, mcid)| {
                    self.removed.lost_spans.contains(&Span { owner, mcid })
                });
            if let Some(&copy) = stream.and_then(|stream| self.removed.copies.get(&stream)) {
                dict.insert("Stm", Object::Ref(copy));
            }
            return Ok(Pruned {
                kept: Some(dict),
                lost_glyphs,
            });
        }
        let page = dict.get_ref(b"Pg").or(page);
        let mut lost_glyphs = false;
        if let Some(kids) = dict.get(b"K").cloned() {
            let pruned = self.kids(overlay, &kids, page, depth + 1)?;
            match pruned.kept {
                Some(kept) => dict.insert("K", kept),
                None => dict.remove(b"K"),
            };
            lost_glyphs = pruned.lost_glyphs;
        }
        if lost_glyphs {
            for key in TEXT_KEYS {
                if dict.remove(key).is_some() {
                    self.texts += 1;
                }
            }
        }
        Ok(Pruned {
            kept: Some(dict),
            lost_glyphs,
        })
    }
}
