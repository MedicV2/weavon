use std::collections::BTreeSet;
use std::sync::Arc;

use crate::doc::CosDoc;
use crate::error::{CosError, Result, skip_damage};
use crate::limits::{CosLimits, Limit};
use crate::object::{Dict, Indirect, ObjRef, Object};

/// The page attributes that a page takes from its ancestors when its own
/// dictionary does not set them (ISO 32000-1, 7.7.3.4).
const INHERITABLE: [&str; 4] = ["Resources", "MediaBox", "CropBox", "Rotate"];

/// A page of the page tree.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// The reference of the page object.
    pub r: ObjRef,
    /// The dictionary of the page object, as the file stores it.
    pub dict: Dict,
    sets: [bool; INHERITABLE.len()],
    parent: usize,
    nodes: Arc<[Node]>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Node {
    pub(crate) r: ObjRef,
    parent: Option<usize>,
    inheritable: Dict,
}

fn slot(key: &[u8]) -> Option<usize> {
    INHERITABLE.iter().position(|name| name.as_bytes() == key)
}

impl Page {
    /// Returns the value of `key` on the page or, for an inheritable key
    /// that the page does not set, on its nearest ancestor that sets it.
    pub fn get(&self, key: &[u8]) -> Option<&Object> {
        match slot(key) {
            Some(at) if !self.sets[at] => self.inherited_at(at),
            _ => self.dict.get(key),
        }
    }

    /// Returns the value of `/Resources`, `/MediaBox`, `/CropBox` or
    /// `/Rotate` that the page takes from its nearest ancestor that sets
    /// it, because the page does not set it. A `null` value, or a reference
    /// to a `null` object, counts as absent (ISO 32000-1, 7.3.9 and
    /// 7.3.10), so a page with `/Rotate null` takes the `/Rotate` of its
    /// ancestor.
    pub fn inherited(&self, key: &[u8]) -> Option<&Object> {
        slot(key)
            .filter(|&at| !self.sets[at])
            .and_then(|at| self.inherited_at(at))
    }

    fn inherited_at(&self, at: usize) -> Option<&Object> {
        let key = INHERITABLE[at].as_bytes();
        let mut next = Some(self.parent);
        while let Some(node) = next.and_then(|index| self.nodes.get(index)) {
            if let Some(value) = node.inheritable.get(key) {
                return Some(value);
            }
            next = node.parent;
        }
        None
    }

    /// Returns the page dictionary with the inherited values in it, so the
    /// page keeps its attributes under another parent.
    pub fn materialized(&self) -> Dict {
        let mut dict = self.dict.clone();
        for key in INHERITABLE {
            if let Some(value) = self.inherited(key.as_bytes()) {
                dict.insert(key, value.clone());
            }
        }
        dict
    }
}

pub(crate) struct PageTree {
    pub(crate) pages: Vec<Page>,
    pub(crate) nodes: Arc<[Node]>,
}

impl CosDoc<'_> {
    /// Returns the pages of the document in page order.
    ///
    /// # Errors
    ///
    /// [`CosError::Cycle`] when a node of the page tree is its own
    /// ancestor, [`CosError::Limit`] when the tree has more than
    /// [`CosLimits::max_depth`](crate::CosLimits::max_depth) levels, and
    /// [`CosError::Malformed`] when the catalog has no `/Pages` node, a
    /// node has no `/Kids` array of references, a `/Kids` item is not a
    /// `/Page` or a `/Pages` dictionary, a node occurs two times, or the
    /// `/Count` of a node is not the number of pages under it (ISO
    /// 32000-1, 7.7.3.2).
    pub fn pages(&self) -> Result<Vec<Page>> {
        Ok(self.page_tree(self.limits())?.pages)
    }

    pub(crate) fn page_tree(&self, walk_limits: &CosLimits) -> Result<PageTree> {
        let root = self
            .catalog()?
            .get_ref(b"Pages")
            .ok_or_else(|| CosError::malformed(0, "the catalog has no /Pages reference"))?;
        let mut walk = Walk {
            doc: self,
            walk_limits,
            path: Vec::new(),
            seen: BTreeSet::new(),
            nodes: Vec::new(),
            leaves: Vec::new(),
        };
        walk.pages_under(root, None)?;
        walk_limits.check()?;
        let nodes: Arc<[Node]> = walk.nodes.into();
        let pages = walk
            .leaves
            .into_iter()
            .map(|leaf| Page {
                r: leaf.r,
                dict: leaf.dict,
                sets: leaf.sets,
                parent: leaf.parent,
                nodes: Arc::clone(&nodes),
            })
            .collect();
        Ok(PageTree { pages, nodes })
    }
}

struct Leaf {
    r: ObjRef,
    dict: Dict,
    sets: [bool; INHERITABLE.len()],
    parent: usize,
}

struct Walk<'d, 's> {
    doc: &'d CosDoc<'s>,
    walk_limits: &'d CosLimits,
    path: Vec<ObjRef>,
    seen: BTreeSet<ObjRef>,
    nodes: Vec<Node>,
    leaves: Vec<Leaf>,
}

impl Walk<'_, '_> {
    fn pages_under(&mut self, r: ObjRef, parent: Option<usize>) -> Result<usize> {
        self.walk_limits.check()?;
        if self.path.contains(&r) {
            return Err(CosError::Cycle(r));
        }
        if self.path.len() >= self.walk_limits.max_depth {
            return Err(CosError::Limit(Limit::Depth));
        }
        if !self.seen.insert(r) {
            return Err(CosError::malformed(0, "a page tree node occurs two times"));
        }
        let Indirect::Object(Object::Dict(mut dict)) = self.doc.get_object(r)? else {
            return Err(CosError::malformed(
                0,
                "a /Kids item is not a reference to a dictionary",
            ));
        };
        let is_node = match dict.get_name(b"Type") {
            Some(name) => name.as_bytes() == b"Pages",
            None => dict.get(b"Kids").is_some(),
        };
        if !is_node {
            if !dict.has_name(b"Type", b"Page") {
                return Err(CosError::malformed(
                    0,
                    "a /Kids item is not a /Page or a /Pages dictionary",
                ));
            }
            let Some(parent) = parent else {
                return Err(CosError::malformed(
                    0,
                    "the /Pages entry of the catalog is a page and not a page tree node",
                ));
            };
            let mut sets = [false; INHERITABLE.len()];
            for (at, key) in INHERITABLE.into_iter().enumerate() {
                sets[at] = self.is_set(dict.get(key.as_bytes()))?;
            }
            self.leaves.push(Leaf {
                r,
                dict,
                sets,
                parent,
            });
            return Ok(1);
        }
        let mut inheritable = Dict::new();
        for key in INHERITABLE {
            if let Some(value) = dict.remove(key.as_bytes())
                && self.is_set(Some(&value))?
            {
                inheritable.insert(key, value);
            }
        }
        let kids = match dict
            .get(b"Kids")
            .map(|kids| self.doc.resolve(kids))
            .transpose()?
        {
            Some(Indirect::Object(Object::Array(kids))) => kids,
            _ => {
                return Err(CosError::malformed(
                    0,
                    "a page tree node has no /Kids array",
                ));
            }
        };
        let index = self.nodes.len();
        self.nodes.push(Node {
            r,
            parent,
            inheritable,
        });
        self.path.push(r);
        let mut count = 0usize;
        for kid in kids {
            let Object::Ref(kid) = kid else {
                return Err(CosError::malformed(
                    0,
                    "a /Kids item is not a reference to a dictionary",
                ));
            };
            count = count.saturating_add(self.pages_under(kid, Some(index))?);
        }
        self.path.pop();
        let declared = match dict.get(b"Count").map(|count| self.doc.resolve(count)) {
            Some(Ok(Indirect::Object(Object::Int(declared)))) => usize::try_from(declared).ok(),
            Some(Err(error)) => return Err(error),
            _ => None,
        };
        if declared != Some(count) {
            return Err(CosError::malformed(
                0,
                "the /Count of a page tree node is not the number of pages under it",
            ));
        }
        Ok(count)
    }

    /// Returns `false` for an absent value, for `null`, and for a reference
    /// to a `null` object. Each counts as absent (ISO 32000-1, 7.3.9 and
    /// 7.3.10).
    fn is_set(&self, value: Option<&Object>) -> Result<bool> {
        Ok(match value {
            None | Some(Object::Null) => false,
            Some(value @ Object::Ref(_)) => !matches!(
                skip_damage(self.doc.resolve(value))?,
                Some(Indirect::Object(Object::Null))
            ),
            Some(_) => true,
        })
    }
}
