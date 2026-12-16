//! The optional content of a new file (ISO 32000-1, 8.11.4).

use std::collections::BTreeMap;

use crate::doc::{CosDoc, resolve_readable};
use crate::error::{CosError, Result};
use crate::limits::{CosLimits, Limit};
use crate::object::{Dict, Name, ObjRef, Object};
use crate::rewrite::{Copier, Source};

const PLAIN_KEYS: [&str; 3] = ["Name", "Creator", "ListMode"];

pub(crate) fn optional_content<'a, 's>(
    copier: &mut Copier<'a, 's>,
    sources: &[Source<'a, 's>],
    limits: &CosLimits,
) -> Result<Option<Object>> {
    let mut all = Vec::new();
    let mut default = Config::default();
    let mut alternates = Vec::new();
    for &source in sources {
        limits.check()?;
        let doc = source.doc;
        let catalog = doc.catalog()?;
        let Some(Object::Dict(properties)) = resolve_readable(doc, catalog.get(b"OCProperties"))?
        else {
            continue;
        };
        let layers = Layers::read(copier, source, &properties)?;
        if layers.order.is_empty() {
            continue;
        }
        let read = Reader {
            doc,
            layers: &layers,
            limits,
        };
        let own_default = match resolve_readable(doc, properties.get(b"D"))? {
            Some(Object::Dict(own_default)) => own_default,
            _ => Dict::new(),
        };
        read.add(&mut default, &own_default)?;
        if let Some(Object::Array(configs)) = resolve_readable(doc, properties.get(b"Configs"))? {
            for config in &configs {
                limits.check()?;
                if let Some(Object::Dict(config)) = resolve_readable(doc, Some(config))? {
                    let mut alternate = Config {
                        kind: Kind::Alternate,
                        ..Config::default()
                    };
                    read.add(&mut alternate, &config)?;
                    alternates.push(Object::Dict(alternate.into_dict()));
                }
            }
        }
        all.extend(layers.order.iter().map(|&(_, to)| Object::Ref(to)));
    }
    if all.is_empty() {
        return Ok(None);
    }
    let mut properties = Dict::new();
    properties.insert("OCGs", Object::Array(all));
    properties.insert("D", Object::Dict(default.into_dict()));
    if !alternates.is_empty() {
        properties.insert("Configs", Object::Array(alternates));
    }
    Ok(Some(Object::Dict(properties)))
}

struct Layers {
    order: Vec<(ObjRef, ObjRef)>,
    new: BTreeMap<ObjRef, ObjRef>,
}

impl Layers {
    fn read<'a, 's>(
        copier: &mut Copier<'a, 's>,
        source: Source<'a, 's>,
        properties: &Dict,
    ) -> Result<Self> {
        let mut order = Vec::new();
        if let Some(Object::Array(layers)) = resolve_readable(source.doc, properties.get(b"OCGs"))?
        {
            for layer in layers.iter().filter_map(Object::as_reference) {
                if let Some(to) = copier.copied(source, layer)? {
                    order.push((layer, to));
                }
            }
        }
        let new = order.iter().copied().collect();
        Ok(Layers { order, new })
    }
}

/// An optional content configuration dictionary of the new file (ISO
/// 32000-1, Table 101).
#[derive(Default)]
struct Config {
    kind: Kind,
    plain: Dict,
    intents: Vec<Name>,
    on: Vec<Object>,
    off: Vec<Object>,
    order: Vec<Object>,
    radio_groups: Vec<Object>,
    locked: Vec<Object>,
    usage: Vec<Object>,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Kind {
    #[default]
    Default,
    Alternate,
}

#[derive(Clone, Copy)]
enum State {
    On,
    Off,
    Unchanged,
}

impl Config {
    fn into_dict(self) -> Dict {
        let mut dict = self.plain;
        if self.kind == Kind::Alternate {
            dict.insert("BaseState", Object::Name(Name::from("Unchanged")));
        }
        match self.intents.as_slice() {
            [] => {}
            [intent] if intent.as_bytes() == b"View" => {}
            [intent] => {
                dict.insert("Intent", Object::Name(intent.clone()));
            }
            intents => {
                let intents = intents.iter().cloned().map(Object::Name).collect();
                dict.insert("Intent", Object::Array(intents));
            }
        }
        for (key, list) in [
            ("ON", self.on),
            ("OFF", self.off),
            ("Order", self.order),
            ("RBGroups", self.radio_groups),
            ("Locked", self.locked),
            ("AS", self.usage),
        ] {
            if !list.is_empty() {
                dict.insert(key, Object::Array(list));
            }
        }
        dict
    }
}

struct Reader<'r> {
    doc: &'r CosDoc<'r>,
    layers: &'r Layers,
    limits: &'r CosLimits,
}

impl Reader<'_> {
    fn add(&self, config: &mut Config, own: &Dict) -> Result<()> {
        for key in PLAIN_KEYS {
            if config.plain.get(key.as_bytes()).is_none()
                && let Some(value) = self.plain(own.get(key.as_bytes()))?
            {
                config.plain.insert(key, value);
            }
        }
        let intents = match self.plain(own.get(b"Intent"))? {
            Some(Object::Name(intent)) => vec![intent],
            Some(Object::Array(intents)) => intents
                .into_iter()
                .filter_map(|intent| intent.as_name().cloned())
                .collect(),
            _ => vec![Name::from("View")],
        };
        for intent in intents {
            if !config.intents.contains(&intent) {
                config.intents.push(intent);
            }
        }
        // ISO 32000-1, Table 101 gives /BaseState the default ON.
        let base = match own.get_name(b"BaseState").map(Name::as_bytes) {
            Some(b"OFF") => State::Off,
            Some(b"Unchanged") if config.kind == Kind::Alternate => State::Unchanged,
            _ => State::On,
        };
        let on = self.refs(own.get(b"ON"))?;
        let off = self.refs(own.get(b"OFF"))?;
        for &(from, to) in &self.layers.order {
            let state = if off.contains(&from) {
                State::Off
            } else if on.contains(&from) {
                State::On
            } else {
                base
            };
            match state {
                State::On => config.on.push(Object::Ref(to)),
                State::Off => config.off.push(Object::Ref(to)),
                State::Unchanged => {}
            }
        }
        match own.get(b"Order") {
            Some(order) => {
                if let Some(Object::Array(order)) = self.order(order, 0)? {
                    config.order.extend(order);
                }
            }
            None => config
                .order
                .extend(self.layers.order.iter().map(|&(_, to)| Object::Ref(to))),
        }
        if let Some(Object::Array(groups)) = resolve_readable(self.doc, own.get(b"RBGroups"))? {
            for group in &groups {
                let group = self.layer_list(Some(group))?;
                if !group.is_empty() {
                    config.radio_groups.push(Object::Array(group));
                }
            }
        }
        config.locked.extend(self.layer_list(own.get(b"Locked"))?);
        if let Some(Object::Array(usage)) = resolve_readable(self.doc, own.get(b"AS"))? {
            for usage in &usage {
                if let Some(usage) = self.usage(usage)? {
                    config.usage.push(usage);
                }
            }
        }
        Ok(())
    }

    fn plain(&self, value: Option<&Object>) -> Result<Option<Object>> {
        Ok(match resolve_readable(self.doc, value)? {
            Some(plain @ (Object::String(_) | Object::Name(_))) => Some(plain),
            Some(Object::Array(names)) if names.iter().all(|name| name.as_name().is_some()) => {
                Some(Object::Array(names))
            }
            _ => None,
        })
    }

    fn refs(&self, value: Option<&Object>) -> Result<Vec<ObjRef>> {
        Ok(match resolve_readable(self.doc, value)? {
            Some(Object::Array(items)) => items.iter().filter_map(Object::as_reference).collect(),
            _ => Vec::new(),
        })
    }

    fn layer_list(&self, value: Option<&Object>) -> Result<Vec<Object>> {
        Ok(self
            .refs(value)?
            .into_iter()
            .filter_map(|layer| Some(Object::Ref(*self.layers.new.get(&layer)?)))
            .collect())
    }

    fn usage(&self, usage: &Object) -> Result<Option<Object>> {
        let Some(Object::Dict(usage)) = resolve_readable(self.doc, Some(usage))? else {
            return Ok(None);
        };
        let layers = self.layer_list(usage.get(b"OCGs"))?;
        if layers.is_empty() {
            return Ok(None);
        }
        let mut copy = Dict::new();
        if let Some(event) = self.plain(usage.get(b"Event"))? {
            copy.insert("Event", event);
        }
        if let Some(category) = self.plain(usage.get(b"Category"))? {
            copy.insert("Category", category);
        }
        copy.insert("OCGs", Object::Array(layers));
        Ok(Some(Object::Dict(copy)))
    }

    fn order(&self, item: &Object, depth: usize) -> Result<Option<Object>> {
        if let Object::Ref(layer) = item
            && let Some(&to) = self.layers.new.get(layer)
        {
            return Ok(Some(Object::Ref(to)));
        }
        Ok(match resolve_readable(self.doc, Some(item))? {
            Some(label @ Object::String(_)) => Some(label),
            Some(Object::Array(items)) => {
                if depth >= self.limits.max_depth {
                    return Err(CosError::Limit(Limit::Depth));
                }
                let mut kept = Vec::with_capacity(items.len());
                for item in &items {
                    kept.extend(self.order(item, depth + 1)?);
                }
                let has_layer = kept
                    .iter()
                    .any(|item| matches!(item, Object::Ref(_) | Object::Array(_)));
                has_layer.then_some(Object::Array(kept))
            }
            _ => None,
        })
    }
}
