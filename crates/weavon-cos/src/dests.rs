use std::collections::{BTreeMap, BTreeSet};

use crate::doc::{CosDoc, resolve_readable};
use crate::error::Result;
use crate::limits::CosLimits;
use crate::object::{ObjRef, Object};

pub(crate) struct NamedDests {
    names: BTreeMap<Vec<u8>, Object>,
    strings: BTreeMap<Vec<u8>, Object>,
}

impl NamedDests {
    pub(crate) fn read(doc: &CosDoc<'_>, limits: &CosLimits) -> Result<Self> {
        let catalog = doc.catalog()?;
        let mut dests = NamedDests {
            names: BTreeMap::new(),
            strings: BTreeMap::new(),
        };
        if let Some(Object::Dict(dict)) = resolve_readable(doc, catalog.get(b"Dests"))? {
            for (key, value) in dict.iter() {
                dests.names.insert(key.as_bytes().to_vec(), value.clone());
            }
        }
        let tree = match resolve_readable(doc, catalog.get(b"Names"))? {
            Some(Object::Dict(names)) => names.get(b"Dests").cloned(),
            _ => None,
        };
        if let Some(tree) = tree {
            dests.read_tree(doc, tree, limits)?;
        }
        Ok(dests)
    }

    fn read_tree(&mut self, doc: &CosDoc<'_>, root: Object, limits: &CosLimits) -> Result<()> {
        let mut stack = vec![root];
        let mut seen = BTreeSet::new();
        while let Some(node) = stack.pop() {
            limits.check()?;
            if let Object::Ref(r) = node
                && !seen.insert(r)
            {
                continue;
            }
            let Some(Object::Dict(dict)) = resolve_readable(doc, Some(&node))? else {
                continue;
            };
            if let Some(Object::Array(pairs)) = resolve_readable(doc, dict.get(b"Names"))? {
                for [key, value] in pairs.as_chunks::<2>().0 {
                    if let Object::String(key) = key {
                        self.strings
                            .entry(key.bytes.clone())
                            .or_insert_with(|| value.clone());
                    }
                }
            }
            if let Some(Object::Array(kids)) = resolve_readable(doc, dict.get(b"Kids"))? {
                stack.extend(kids.into_iter().rev());
            }
        }
        Ok(())
    }

    pub(crate) fn get(&self, name: &Object) -> Option<&Object> {
        match name {
            Object::Name(name) => self.names.get(name.as_bytes()),
            Object::String(string) => self.strings.get(&string.bytes),
            _ => None,
        }
    }
}

/// An explicit destination (ISO 32000-1, Table 151).
pub(crate) struct Target {
    pub(crate) page: ObjRef,
    view: Vec<Object>,
}

impl Target {
    pub(crate) fn parse(dest: &Object) -> Option<Self> {
        let [Object::Ref(page), view @ ..] = dest.as_array()? else {
            return None;
        };
        let [Object::Name(kind), parameters @ ..] = view else {
            return None;
        };
        let (count, may_be_null) = match kind.as_bytes() {
            b"Fit" | b"FitB" => (0, false),
            b"FitH" | b"FitV" | b"FitBH" | b"FitBV" => (1, true),
            b"XYZ" => (3, true),
            b"FitR" => (4, false),
            _ => return None,
        };
        let valid = parameters.len() == count
            && parameters.iter().all(|parameter| match parameter {
                Object::Int(_) | Object::Real(_) => true,
                Object::Null => may_be_null,
                _ => false,
            });
        valid.then(|| Target {
            page: *page,
            view: view.to_vec(),
        })
    }

    pub(crate) fn with_page(self, page: ObjRef) -> Object {
        let mut dest = Vec::with_capacity(self.view.len() + 1);
        dest.push(Object::Ref(page));
        dest.extend(self.view);
        Object::Array(dest)
    }
}
