use std::collections::{BTreeMap, BTreeSet};

use crate::error::{CosError, Result};
use crate::limits::{CosLimits, Limit};
use crate::object::{Dict, Indirect, Name, ObjRef, Object, PdfString};
use crate::rewrite::{Copier, Source};

#[derive(Default)]
struct Tree {
    document: Option<ObjRef>,
    kids: Vec<Object>,
    parents: Vec<Object>,
    ids: BTreeMap<Vec<u8>, ObjRef>,
    roles: BTreeMap<Name, Object>,
    reserved_roles: BTreeSet<Name>,
    classes: BTreeMap<Name, Object>,
    reserved_classes: BTreeSet<Name>,
    namespaces: BTreeSet<ObjRef>,
    entries: usize,
}

struct Part<'a, 's> {
    source: Source<'a, 's>,
    nodes: Vec<Element>,
    roles: Dict,
    classes: Dict,
    to: ObjRef,
    lang: Option<PdfString>,
}

struct Element {
    from: Option<ObjRef>,
    parent: usize,
    depth: usize,
    dict: Dict,
    kids: Vec<Kid>,
    keep: bool,
}

enum Kid {
    Element(usize),
    Content {
        item: Object,
        owner: ObjRef,
        mcid: Option<usize>,
    },
}

fn invalid() -> CosError {
    CosError::malformed(0, "invalid PDF structure tree")
}

fn resolve(source: Source<'_, '_>, value: Object) -> Result<Object> {
    Ok(resolve_with_holder(source, value)?.1)
}

fn resolve_with_holder(source: Source<'_, '_>, value: Object) -> Result<(Option<ObjRef>, Object)> {
    if !matches!(value, Object::Ref(_)) {
        return Ok((None, value));
    }
    match source.doc.resolve_with_holder(&value)? {
        (r, Indirect::Object(value)) => Ok((r, value)),
        (_, Indirect::Stream(_)) => Err(invalid()),
    }
}

pub(super) fn assemble<'a, 's>(
    copier: &mut Copier<'a, 's>,
    sources: &[Source<'a, 's>],
    catalog: &mut Dict,
    limits: &CosLimits,
) -> Result<()> {
    let mut tree = Tree::default();
    let mut root = None;
    let mut mark = Dict::new();
    let mut all_marked = true;
    let mut parts = Vec::new();
    let mut inputs = Vec::with_capacity(sources.len());
    for &source in sources {
        limits.check()?;
        let mut input = source.doc.catalog()?;
        let lang = match input.remove(b"Lang") {
            Some(value) => match resolve(source, value)? {
                Object::String(lang) => Some(lang),
                _ => return Err(invalid()),
            },
            None => None,
        };
        inputs.push((source, input, lang));
    }
    let shared = inputs
        .first()
        .and_then(|(_, _, lang)| lang.as_ref())
        .filter(|first| {
            inputs
                .iter()
                .all(|(_, _, lang)| lang.as_ref().is_some_and(|lang| lang.bytes == first.bytes))
        })
        .cloned();
    if let Some(lang) = &shared {
        catalog.insert("Lang", Object::String(lang.clone()));
    }
    for (source, mut input, lang) in inputs {
        limits.check()?;
        let mut marked = false;
        if let Some(value) = input.remove(b"MarkInfo") {
            let Object::Dict(info) = resolve(source, value)? else {
                return Err(invalid());
            };
            if let Some(value) = info.get(b"Marked") {
                marked = resolve(source, value.clone())?.as_bool() == Some(true);
            }
            let info = copier.remap_dict(source, &info)?;
            for (key, value) in info.iter() {
                if mark.get(key.as_bytes()).is_none() || value.as_bool() == Some(true) {
                    mark.insert(key.clone(), value.clone());
                }
            }
        }
        let Some(value) = input.remove(b"StructTreeRoot") else {
            all_marked = false;
            continue;
        };
        all_marked &= marked;
        let to = match root {
            Some(to) => to,
            None => {
                let to = copier.reserve()?;
                root = Some(to);
                if sources.len() > 1 {
                    tree.document = Some(copier.reserve()?);
                }
                to
            }
        };
        if let Object::Ref(r) = value {
            copier.redirect(source, r, Object::Ref(to));
        }
        let Object::Dict(dict) = resolve(source, value)? else {
            return Err(invalid());
        };
        if source.index == 0 {
            for key in ["Metadata", "ViewerPreferences", "OutputIntents"] {
                if let Some(value) = input.get(key.as_bytes()) {
                    catalog.insert(key, copier.remap(source, value)?);
                }
            }
        }
        let lang = lang.filter(|_| shared.is_none());
        parts.push(tree.part(copier, source, dict, to, lang, limits)?);
    }
    for part in parts {
        tree.append(copier, part, limits)?;
    }
    if !mark.is_empty() {
        mark.insert("Marked", Object::Bool(all_marked));
        catalog.insert("MarkInfo", Object::Dict(mark));
    }
    if let Some(root) = root {
        tree.write(copier, root, limits)?;
        catalog.insert("StructTreeRoot", Object::Ref(root));
    }
    Ok(())
}

impl Tree {
    fn part<'a, 's>(
        &mut self,
        copier: &Copier<'a, 's>,
        source: Source<'a, 's>,
        mut dict: Dict,
        to: ObjRef,
        lang: Option<PdfString>,
        limits: &CosLimits,
    ) -> Result<Part<'a, 's>> {
        let roles = map_of(source, dict.remove(b"RoleMap"))?;
        let classes = map_of(source, dict.remove(b"ClassMap"))?;
        let nodes = self.read(copier, source, dict, limits)?;
        for (_, value) in roles.iter() {
            reserve(source, value, &roles, &mut self.reserved_roles, limits)?;
        }
        for node in nodes.iter().skip(1).filter(|node| node.keep) {
            if let Some(role) = node.dict.get(b"S") {
                reserve(source, role, &roles, &mut self.reserved_roles, limits)?;
            }
            if let Some(class) = node.dict.get(b"C") {
                reserve(source, class, &classes, &mut self.reserved_classes, limits)?;
            }
        }
        Ok(Part {
            source,
            nodes,
            roles,
            classes,
            to,
            lang,
        })
    }

    fn append<'a, 's>(
        &mut self,
        copier: &mut Copier<'a, 's>,
        part: Part<'a, 's>,
        limits: &CosLimits,
    ) -> Result<()> {
        let Part {
            source,
            mut nodes,
            roles,
            classes,
            to,
            lang,
        } = part;
        let mut seen = BTreeSet::new();
        let mut ids = BTreeMap::new();
        let mut refs = vec![None; nodes.len()];
        if nodes[0].kids.len() > 1 && self.document.is_none() {
            self.document = Some(copier.reserve()?);
        }
        refs[0] = Some(self.document.unwrap_or(to));
        for (i, node) in nodes.iter_mut().enumerate().skip(1) {
            limits.check()?;
            if node.keep {
                refs[i] = Some(copier.reserve()?);
            }
            if let Some(from) = node.from {
                copier.redirect(source, from, refs[i].map_or(Object::Null, Object::Ref));
            }
            if let Some(id) = node.dict.remove(b"ID") {
                let Object::String(mut id) = resolve(source, id)? else {
                    return Err(invalid());
                };
                let Some(target) = refs[i] else {
                    ids.insert(id.bytes, None);
                    continue;
                };
                if self.ids.contains_key(&id.bytes) {
                    let mut n = self.ids.len();
                    let old = id.bytes;
                    loop {
                        limits.check()?;
                        id.bytes = format!("id-{n}").into_bytes();
                        if !self.ids.contains_key(&id.bytes) {
                            break;
                        }
                        n += 1;
                    }
                    ids.insert(old, Some(id.clone()));
                }
                self.ids.insert(id.bytes.clone(), target);
                node.dict.insert("ID", Object::String(id));
            }
        }
        let roles = merge_map(
            copier,
            source,
            roles,
            &mut self.roles,
            &self.reserved_roles,
            None,
            limits,
        )?;
        let classes = merge_map(
            copier,
            source,
            classes,
            &mut self.classes,
            &self.reserved_classes,
            Some(&ids),
            limits,
        )?;
        for (i, node) in nodes.into_iter().enumerate() {
            limits.check()?;
            let Some(target) = refs[i] else { continue };
            let mut kids = Vec::new();
            for kid in node.kids {
                limits.check()?;
                match kid {
                    Kid::Element(index) => {
                        if let Some(child) = refs[index] {
                            kids.push(Object::Ref(child));
                        }
                    }
                    Kid::Content { item, owner, mcid } => {
                        let name = if mcid.is_some() {
                            "StructParents"
                        } else {
                            "StructParent"
                        };
                        let key = copier.parent_key(source, owner, name)?;
                        self.bind(key as usize, mcid, target, limits)?;
                        kids.push(copier.remap(source, &item)?);
                    }
                }
            }
            if i == 0 {
                self.kids.extend(kids);
                continue;
            }
            let mut elem = node.dict;
            elem.remove(b"P");
            if self.document.is_some() && node.parent == 0 && elem.has_name(b"S", b"Document") {
                elem.insert("S", Object::Name("Part".into()));
            }
            if node.parent == 0
                && elem.get(b"Lang").is_none()
                && let Some(lang) = &lang
            {
                elem.insert("Lang", Object::String(lang.clone()));
            }
            rename(source, &mut elem, "S", &roles)?;
            rename(source, &mut elem, "C", &classes)?;
            if !ids.is_empty()
                && let Some(value) = elem.remove(b"A")
            {
                elem.insert("A", attributes(source, value, &ids, limits)?);
            }
            let ns = elem.get_ref(b"NS");
            let mut elem = copier.remap_dict(source, &elem)?;
            if let Some(ns) = ns {
                self.add_namespaces(copier, source, ns, &mut seen, limits)?;
            }
            elem.insert("P", Object::Ref(refs[node.parent].ok_or_else(invalid)?));
            if !kids.is_empty() {
                elem.insert("K", Object::Array(kids));
            }
            copier.put(target, &Object::Dict(elem))?;
        }
        Ok(())
    }

    fn write(self, copier: &mut Copier<'_, '_>, root: ObjRef, limits: &CosLimits) -> Result<()> {
        let mut dict = Dict::new();
        dict.insert("Type", Object::Name("StructTreeRoot".into()));
        if let Some(document) = self.document {
            let mut elem = Dict::new();
            elem.insert("Type", Object::Name("StructElem".into()));
            elem.insert("S", Object::Name("Document".into()));
            elem.insert("P", Object::Ref(root));
            elem.insert("K", Object::Array(self.kids));
            copier.put(document, &Object::Dict(elem))?;
            dict.insert("K", Object::Ref(document));
        } else {
            dict.insert("K", Object::Array(self.kids));
        }
        let mut nums = Vec::new();
        dict.insert("ParentTreeNextKey", Object::Int(self.parents.len() as i64));
        for (i, value) in self.parents.into_iter().enumerate() {
            limits.check()?;
            nums.extend([Object::Int(i as i64), value]);
        }
        let mut parents = Dict::new();
        parents.insert("Nums", Object::Array(nums));
        let parent_ref = copier.reserve()?;
        copier.put(parent_ref, &Object::Dict(parents))?;
        dict.insert("ParentTree", Object::Ref(parent_ref));
        if !self.ids.is_empty() {
            let mut names = Vec::new();
            for (id, target) in self.ids {
                limits.check()?;
                names.extend([Object::String(PdfString::literal(id)), Object::Ref(target)]);
            }
            let mut ids = Dict::new();
            ids.insert("Names", Object::Array(names));
            dict.insert("IDTree", Object::Dict(ids));
        }
        if !self.namespaces.is_empty() {
            let namespaces = self.namespaces.into_iter().map(Object::Ref).collect();
            dict.insert("Namespaces", Object::Array(namespaces));
        }
        for (key, map) in [("RoleMap", self.roles), ("ClassMap", self.classes)] {
            if !map.is_empty() {
                dict.insert(key, Object::Dict(map.into_iter().collect()));
            }
        }
        copier.put(root, &Object::Dict(dict))?;
        Ok(())
    }

    fn add_namespaces<'a, 's>(
        &mut self,
        copier: &mut Copier<'a, 's>,
        source: Source<'a, 's>,
        ns: ObjRef,
        seen: &mut BTreeSet<ObjRef>,
        limits: &CosLimits,
    ) -> Result<()> {
        let mut stack = vec![ns];
        while let Some(r) = stack.pop() {
            limits.check()?;
            if !seen.insert(r) {
                continue;
            }
            let Indirect::Object(Object::Dict(dict)) = source.doc.get_object(r)? else {
                continue;
            };
            if let Object::Ref(to) = copier.remap(source, &Object::Ref(r))? {
                self.namespaces.insert(to);
            }
            let Some(map) = dict.get(b"RoleMapNS") else {
                continue;
            };
            let Indirect::Object(Object::Dict(map)) = source.doc.resolve(map)? else {
                continue;
            };
            for (_, target) in map.iter() {
                limits.check()?;
                if let Indirect::Object(Object::Array(target)) = source.doc.resolve(target)?
                    && let Some(&Object::Ref(next)) = target.get(1)
                {
                    stack.push(next);
                }
            }
        }
        Ok(())
    }

    fn charge(&mut self, count: usize, limits: &CosLimits) -> Result<()> {
        self.entries = self.entries.saturating_add(count);
        if self.entries > limits.max_entries {
            return Err(CosError::Limit(Limit::Entries));
        }
        Ok(())
    }

    fn bind(
        &mut self,
        key: usize,
        mcid: Option<usize>,
        target: ObjRef,
        limits: &CosLimits,
    ) -> Result<()> {
        if key == self.parents.len() {
            self.charge(2, limits)?;
            self.parents.push(Object::Null);
        }
        let Some(mcid) = mcid else {
            if self.parents[key] != Object::Null {
                return Err(invalid());
            }
            self.parents[key] = Object::Ref(target);
            return Ok(());
        };
        let size = mcid.checked_add(1).ok_or(CosError::Limit(Limit::Entries))?;
        let len = self.parents[key].as_array().map_or(0, <[_]>::len);
        self.charge(size.saturating_sub(len), limits)?;
        if self.parents[key] == Object::Null {
            self.parents[key] = Object::Array(Vec::new());
        }
        let Object::Array(items) = &mut self.parents[key] else {
            return Err(invalid());
        };
        if size > items.len() {
            items.resize(size, Object::Null);
        }
        if items[mcid] != Object::Null {
            return Err(invalid());
        }
        items[mcid] = Object::Ref(target);
        Ok(())
    }

    fn read<'a, 's>(
        &mut self,
        copier: &Copier<'a, 's>,
        source: Source<'a, 's>,
        root: Dict,
        limits: &CosLimits,
    ) -> Result<Vec<Element>> {
        let mut nodes = vec![Element {
            from: None,
            parent: 0,
            depth: 0,
            dict: root,
            kids: Vec::new(),
            keep: true,
        }];
        let mut seen = BTreeSet::new();
        let mut at = 0;
        while at < nodes.len() {
            limits.check()?;
            let depth = nodes[at].depth + 1;
            if depth > limits.max_depth.min(source.doc.limits().max_depth) {
                return Err(CosError::Limit(Limit::Depth));
            }
            let dict = &mut nodes[at].dict;
            let page = page_of(dict, None)?;
            let selected = page.map(|p| copier.selected(source, p)).transpose()?;
            if selected == Some(false) {
                dict.remove(b"Pg");
            }
            let value = dict.remove(b"K").unwrap_or(Object::Null);
            let (holder, value) = resolve_with_holder(source, value)?;
            let (single, kids) = match value {
                Object::Array(kids) => (None, kids),
                Object::Null if holder.is_none() => (None, Vec::new()),
                kid => (holder, vec![kid]),
            };
            self.charge(kids.len(), limits)?;
            if kids.is_empty() && selected != Some(false) {
                nodes[at].keep = true;
            }
            for value in kids {
                limits.check()?;
                let (holder, item) = resolve_with_holder(source, value)?;
                let from = single.or(holder);
                let (owner, mcid) = match &item {
                    Object::Int(id) => {
                        let page = page.ok_or_else(invalid)?;
                        if selected != Some(true) {
                            continue;
                        }
                        (page, Some(*id))
                    }
                    Object::Dict(d)
                        if d.has_name(b"Type", b"MCR") || d.has_name(b"Type", b"OBJR") =>
                    {
                        let page = page_of(d, page)?.ok_or_else(invalid)?;
                        if !copier.selected(source, page)? {
                            continue;
                        }
                        if d.has_name(b"Type", b"OBJR") {
                            let obj = d.get_ref(b"Obj").ok_or_else(invalid)?;
                            if copier.omitted(source, obj) {
                                continue;
                            }
                            if source.doc.get_object(obj)?.dict().is_none() {
                                return Err(invalid());
                            }
                            (obj, None)
                        } else {
                            let owner = match d.get(b"Stm") {
                                Some(Object::Ref(stream))
                                    if source.doc.get_object(*stream)?.as_stream().is_some() =>
                                {
                                    *stream
                                }
                                Some(_) => return Err(invalid()),
                                None => page,
                            };
                            (owner, Some(d.get_int(b"MCID").ok_or_else(invalid)?))
                        }
                    }
                    Object::Dict(d) if d.get(b"S").is_some() => {
                        if let Some(r) = from
                            && !seen.insert(r)
                        {
                            return Err(CosError::Cycle(r));
                        }
                        if nodes.len() >= limits.max_objects as usize {
                            return Err(CosError::Limit(Limit::Objects));
                        }
                        self.charge(d.len(), limits)?;
                        let index = nodes.len();
                        nodes[at].kids.push(Kid::Element(index));
                        let Object::Dict(dict) = item else {
                            return Err(invalid());
                        };
                        nodes.push(Element {
                            from,
                            parent: at,
                            depth,
                            dict,
                            kids: Vec::new(),
                            keep: false,
                        });
                        continue;
                    }
                    _ => return Err(invalid()),
                };
                if at == 0 {
                    return Err(invalid());
                }
                let mcid = mcid
                    .map(usize::try_from)
                    .transpose()
                    .map_err(|_| invalid())?;
                nodes[at].kids.push(Kid::Content { item, owner, mcid });
                nodes[at].keep = true;
            }
            at += 1;
        }
        keep_ancestors(&mut nodes, limits)?;
        Ok(nodes)
    }
}

fn keep_ancestors(nodes: &mut [Element], limits: &CosLimits) -> Result<()> {
    for i in (1..nodes.len()).rev() {
        limits.check()?;
        let parent = nodes[i].parent;
        debug_assert!(parent < i);
        if nodes[i].keep {
            nodes[parent].keep = true;
        }
    }
    Ok(())
}

fn page_of(dict: &Dict, default: Option<ObjRef>) -> Result<Option<ObjRef>> {
    match dict.get(b"Pg") {
        Some(Object::Ref(r)) => Ok(Some(*r)),
        None => Ok(default),
        _ => Err(invalid()),
    }
}

type IdChanges = BTreeMap<Vec<u8>, Option<PdfString>>;

fn attributes(
    source: Source<'_, '_>,
    value: Object,
    ids: &IdChanges,
    limits: &CosLimits,
) -> Result<Object> {
    let mut value = resolve(source, value)?;
    let entries = match &mut value {
        Object::Array(items) => items.as_mut_slice(),
        single => std::slice::from_mut(single),
    };
    for entry in entries {
        limits.check()?;
        if let Object::Ref(_) = entry {
            *entry = resolve(source, entry.clone())?;
        }
        let Object::Dict(dict) = entry else { continue };
        let Some(headers) = dict.remove(b"Headers") else {
            continue;
        };
        let Object::Array(headers) = resolve(source, headers)? else {
            return Err(invalid());
        };
        let mut kept = Vec::new();
        for header in headers {
            limits.check()?;
            let Object::String(id) = resolve(source, header)? else {
                return Err(invalid());
            };
            match ids.get(&id.bytes) {
                Some(Some(new)) => kept.push(Object::String(new.clone())),
                None => kept.push(Object::String(id)),
                Some(None) => {}
            }
        }
        if !kept.is_empty() {
            dict.insert("Headers", Object::Array(kept));
        }
    }
    Ok(value)
}

fn map_of(source: Source<'_, '_>, value: Option<Object>) -> Result<Dict> {
    match value.map(|value| resolve(source, value)).transpose()? {
        Some(Object::Dict(dict)) => Ok(dict),
        Some(_) => Err(invalid()),
        None => Ok(Dict::new()),
    }
}

fn reserve(
    source: Source<'_, '_>,
    value: &Object,
    map: &Dict,
    reserved: &mut BTreeSet<Name>,
    limits: &CosLimits,
) -> Result<()> {
    let value = resolve(source, value.clone())?;
    let items = match &value {
        Object::Array(items) => items.as_slice(),
        single => std::slice::from_ref(single),
    };
    for item in items {
        limits.check()?;
        if let Object::Name(name) = item
            && map.get(name.as_bytes()).is_none()
        {
            reserved.insert(name.clone());
        }
    }
    Ok(())
}

fn merge_map<'a, 's>(
    copier: &mut Copier<'a, 's>,
    source: Source<'a, 's>,
    dict: Dict,
    map: &mut BTreeMap<Name, Object>,
    reserved: &BTreeSet<Name>,
    ids: Option<&IdChanges>,
    limits: &CosLimits,
) -> Result<BTreeMap<Name, Name>> {
    let mut changes = BTreeMap::new();
    let mut entries = Vec::with_capacity(dict.len());
    let mut stale = Vec::new();
    let mut shared: BTreeMap<Name, Vec<Name>> = BTreeMap::new();
    for (key, value) in dict.iter() {
        limits.check()?;
        let value = if let Some(changes) = ids.filter(|changes| !changes.is_empty()) {
            copier.remap(source, &attributes(source, value.clone(), changes, limits)?)?
        } else {
            copier.remap(source, value)?
        };
        match map.get(key) {
            Some(old) if *old == value => {
                if let Object::Name(target) = &value {
                    shared.entry(target.clone()).or_default().push(key.clone());
                }
            }
            None if !reserved.contains(key) => {}
            _ => stale.push(key.clone()),
        }
        entries.push((key.clone(), value));
    }
    let mut next = map.len();
    while let Some(key) = stale.pop() {
        if changes.contains_key(&key) {
            continue;
        }
        let name = loop {
            limits.check()?;
            let name = Name::new(format!("Tag{next}"));
            next += 1;
            if !map.contains_key(&name)
                && dict.get(name.as_bytes()).is_none()
                && !reserved.contains(&name)
            {
                break name;
            }
        };
        stale.extend(shared.remove(&key).unwrap_or_default());
        changes.insert(key, name);
    }
    for (key, mut value) in entries {
        limits.check()?;
        if let Object::Name(target) = &mut value
            && let Some(new) = changes.get(target)
        {
            *target = new.clone();
        }
        let name = changes.get(&key).cloned().unwrap_or(key);
        if map.get(&name) == Some(&value) {
            continue;
        }
        if map.len() >= limits.max_entries {
            return Err(CosError::Limit(Limit::Entries));
        }
        map.insert(name, value);
    }
    Ok(changes)
}

fn rename(
    source: Source<'_, '_>,
    dict: &mut Dict,
    key: &str,
    changes: &BTreeMap<Name, Name>,
) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    if let Some(value) = dict.remove(key.as_bytes()) {
        let mut value = resolve(source, value)?;
        let items = match &mut value {
            Object::Array(items) => items.as_mut_slice(),
            single => std::slice::from_mut(single),
        };
        for item in items {
            if let Object::Name(name) = item
                && let Some(new) = changes.get(name)
            {
                *name = new.clone();
            }
        }
        dict.insert(key, value);
    }
    Ok(())
}
