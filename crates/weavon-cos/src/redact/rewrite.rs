use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::content::{self, Item};
use crate::error::{CosError, Result, skip_damage};
use crate::filters::flate_encode;
use crate::geometry::{Bounds, Matrix, number};
use crate::limits::Limit;
use crate::object::{Dict, Name, ObjRef, Object, PdfString};
use crate::overlay::{Node, Overlay, Stream};
use crate::redact::RedactStats;
use crate::redact::pattern::{self, Pattern};
use crate::redact::structure::{Span, TEXT_KEYS};
use crate::redact::walk::{Fonts, Glyph, Mark, reading_order, walk};
use crate::text;

pub(crate) struct Outcome {
    pub(crate) items: Vec<Item>,
    pub(crate) resources: Dict,
    pub(crate) changed: bool,
    pub(crate) boxes: Vec<Bounds>,
    invoked: Invoked,
}

#[derive(Clone)]
enum Invoked {
    Names(BTreeSet<(&'static [u8], Name)>),
    Any,
}

impl Invoked {
    fn none() -> Invoked {
        Invoked::Names(BTreeSet::new())
    }

    fn extend(&mut self, other: &Invoked) {
        match other {
            Invoked::Names(names) => {
                if let Invoked::Names(mine) = self {
                    mine.extend(names.iter().cloned());
                }
            }
            Invoked::Any => *self = Invoked::Any,
        }
    }
}

/// A property list of marked content that lost its text.
enum Stripped {
    /// The `BDC` operation with the new property list in the content.
    Inline(Item),
    /// The new property list of a name in `/Properties`.
    Named(Name, Dict),
}

#[derive(Clone)]
enum FormResult {
    Same {
        inherits: Invoked,
    },
    Changed {
        copy: ObjRef,
        boxes: Vec<Bounds>,
        inherits: Invoked,
    },
    Cycle,
}

pub(crate) struct Redactor<'p> {
    patterns: &'p [Pattern],
    fonts: Fonts,
    forms: HashMap<(ObjRef, [i64; 6]), FormResult>,
    stack: Vec<ObjRef>,
    page: Option<ObjRef>,
    pub(crate) stats: RedactStats,
    pub(crate) redacted: BTreeSet<ObjRef>,
    pub(crate) lost: BTreeSet<Span>,
    pub(crate) copies: BTreeMap<ObjRef, ObjRef>,
}

/// The operators that build, clip or paint a path (ISO 32000-1, Table 59
/// and Table 60).
const PATH_OPERATORS: [&[u8]; 19] = [
    b"m", b"l", b"c", b"v", b"y", b"h", b"re", b"W", b"W*", b"S", b"s", b"f", b"F", b"f*", b"B",
    b"B*", b"b", b"b*", b"n",
];

impl<'p> Redactor<'p> {
    pub(crate) fn new(patterns: &'p [Pattern]) -> Self {
        Redactor {
            patterns,
            fonts: Fonts::default(),
            forms: HashMap::new(),
            stack: Vec::new(),
            page: None,
            stats: RedactStats::default(),
            redacted: BTreeSet::new(),
            lost: BTreeSet::new(),
            copies: BTreeMap::new(),
        }
    }

    pub(crate) fn next_page(&mut self, page: ObjRef) {
        self.forms.clear();
        self.page = Some(page);
    }

    pub(crate) fn holds_pattern(&self, data: &[u8]) -> bool {
        self.patterns
            .iter()
            .any(|pattern| pattern::in_bytes(pattern, data))
    }

    pub(crate) fn redact(
        &mut self,
        overlay: &mut Overlay<'_, '_>,
        items: Vec<Item>,
        mut resources: Dict,
        ctm: Matrix,
        regions: &[Bounds],
    ) -> Result<Outcome> {
        let found = walk(overlay, &items, &resources, ctm, &mut self.fonts)?;
        let removed = self.removed_glyphs(&found.glyphs, regions);
        let in_region = |bounds: &Bounds| {
            !bounds.is_finite() || regions.iter().any(|region| region.overlaps(*bounds))
        };
        let mut drop = BTreeSet::new();
        let mut replace: HashMap<usize, Vec<Item>> = HashMap::new();
        let mut boxes = Vec::new();
        let mut invoked = Invoked::none();
        let mut properties_changed = false;
        for (&index, mark) in &found.marks {
            match mark {
                Mark::Path {
                    first,
                    bounds,
                    clip,
                } if !regions.is_empty() && in_region(bounds) => {
                    self.stats.paths += 1;
                    if *clip {
                        replace.insert(index, vec![Item::op(b"n", Vec::new())]);
                    } else {
                        let path = (*first..=index).filter(|&at| is_path_op(&items[at]));
                        drop.extend(path);
                    }
                }
                Mark::Image(bounds) if !regions.is_empty() && in_region(bounds) => {
                    self.stats.images += 1;
                    drop.insert(index);
                }
                Mark::Shading { clip } if !regions.is_empty() && in_region(clip) => {
                    self.stats.shadings += 1;
                    drop.insert(index);
                }
                Mark::Form { name, r, ctm } => {
                    match self.redacted_form(overlay, *r, *ctm, &resources, regions)? {
                        FormResult::Same { inherits } => invoked.extend(&inherits),
                        FormResult::Cycle => {
                            drop.insert(index);
                        }
                        FormResult::Changed {
                            copy,
                            boxes: form_boxes,
                            inherits,
                        } => {
                            let fresh = fresh_name(overlay, &resources, name)?;
                            let mut xobjects =
                                overlay.dict(resources.get(b"XObject"))?.unwrap_or_default();
                            xobjects.insert(fresh.clone(), Object::Ref(copy));
                            resources.insert("XObject", Object::Dict(xobjects));
                            replace.insert(index, vec![Item::op(b"Do", vec![Object::Name(fresh)])]);
                            boxes.extend(form_boxes);
                            invoked.extend(&inherits);
                        }
                    }
                }
                Mark::Marked(glyphs) => {
                    let lost = removed[glyphs.clone()].iter().any(|&gone| gone);
                    match self.marked_content(overlay, &items[index], lost, &resources)? {
                        Some(Stripped::Inline(item)) => {
                            replace.insert(index, vec![item]);
                        }
                        Some(Stripped::Named(name, kept)) => {
                            let mut named = overlay
                                .dict(resources.get(b"Properties"))?
                                .unwrap_or_default();
                            named.insert(name, Object::Dict(kept));
                            resources.insert("Properties", Object::Dict(named));
                            properties_changed = true;
                        }
                        None => {}
                    }
                }
                _ => {}
            }
        }
        let mut start = 0;
        while start < found.glyphs.len() {
            let item = found.glyphs[start].item;
            let end = start
                + found.glyphs[start..]
                    .iter()
                    .take_while(|glyph| glyph.item == item)
                    .count();
            let gone = &removed[start..end];
            if gone.iter().any(|&gone| gone) {
                self.stats.glyphs += gone.iter().filter(|&&gone| gone).count() as u64;
                let glyphs = &found.glyphs[start..end];
                let cover = glyphs
                    .iter()
                    .zip(gone)
                    .filter(|(_, gone)| **gone)
                    .map(|(glyph, _)| glyph.bounds)
                    .filter(|bounds| bounds.is_finite())
                    .reduce(Bounds::union);
                boxes.extend(cover);
                replace.insert(item, text_items(&items[item], glyphs, gone));
            }
            start = end;
        }
        let changed = !drop.is_empty() || !replace.is_empty() || properties_changed;
        let mut out = Vec::with_capacity(items.len());
        for (index, item) in items.into_iter().enumerate() {
            if drop.contains(&index) {
                continue;
            }
            match replace.remove(&index) {
                Some(new) => out.extend(new),
                None => out.push(item),
            }
        }
        if let Invoked::Names(names) = &mut invoked {
            for item in &out {
                if let Item::Op { operator, operands } = item
                    && let Some(Object::Name(name)) = operands.first()
                {
                    match operator.as_slice() {
                        b"Do" => names.insert((&b"XObject"[..], name.clone())),
                        b"sh" => names.insert((&b"Shading"[..], name.clone())),
                        _ => continue,
                    };
                }
            }
        }
        prune(overlay, &mut resources, &invoked)?;
        Ok(Outcome {
            items: out,
            resources,
            changed,
            boxes,
            invoked,
        })
    }

    fn removed_glyphs(&self, glyphs: &[Glyph], regions: &[Bounds]) -> Vec<bool> {
        let mut removed: Vec<bool> = glyphs
            .iter()
            .map(|glyph| {
                !regions.is_empty()
                    && (!glyph.bounds.is_finite()
                        || regions.iter().any(|region| region.overlaps(glyph.bounds)))
            })
            .collect();
        if self.patterns.is_empty() {
            return removed;
        }
        for range in pattern::find(
            self.patterns,
            glyphs.iter().map(|glyph| glyph.text.as_str()),
        ) {
            removed[range].fill(true);
        }
        let order = reading_order(glyphs);
        let texts = order.iter().map(|&at| glyphs[at].text.as_str());
        for range in pattern::find(self.patterns, texts) {
            for &at in &order[range] {
                removed[at] = true;
            }
        }
        removed
    }

    fn marked_content(
        &mut self,
        overlay: &Overlay<'_, '_>,
        item: &Item,
        lost: bool,
        resources: &Dict,
    ) -> Result<Option<Stripped>> {
        let Item::Op { operands, operator } = item else {
            return Ok(None);
        };
        let properties = match operands.get(1) {
            Some(Object::Dict(properties)) => properties.clone(),
            Some(Object::Name(name)) => {
                let named = overlay
                    .dict(resources.get(b"Properties"))?
                    .unwrap_or_default();
                match overlay.dict(named.get(name.as_bytes()))? {
                    Some(properties) => properties,
                    None => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        if lost
            && let Some(mcid) = properties.get_int(b"MCID")
            && let Some(owner) = self.stack.last().copied().or(self.page)
        {
            self.lost.insert(Span { owner, mcid });
        }
        let mut kept = properties.clone();
        for key in TEXT_KEYS {
            let Some(Object::String(value)) = overlay.object(properties.get(key))? else {
                continue;
            };
            if lost || pattern::scrub(self.patterns, &text::decode(&value.bytes)).is_some() {
                kept.remove(key);
                self.stats.strings += 1;
            }
        }
        if kept == properties {
            return Ok(None);
        }
        Ok(Some(match &operands[1] {
            Object::Name(name) => Stripped::Named(name.clone(), kept),
            _ => Stripped::Inline(Item::op(
                operator,
                vec![operands[0].clone(), Object::Dict(kept)],
            )),
        }))
    }

    fn redacted_form(
        &mut self,
        overlay: &mut Overlay<'_, '_>,
        r: ObjRef,
        ctm: Matrix,
        parent_resources: &Dict,
        regions: &[Bounds],
    ) -> Result<FormResult> {
        let key = (r, ctm.0.map(|value| (value * 1000.0).round() as i64));
        if let Some(found) = self.forms.get(&key) {
            return Ok(found.clone());
        }
        if self.stack.contains(&r) {
            return Ok(FormResult::Cycle);
        }
        if self.stack.len() >= overlay.limits().max_depth {
            return Err(CosError::Limit(Limit::Depth));
        }
        let Some((_, stream)) = overlay.stream(Some(&Object::Ref(r)))? else {
            return Ok(FormResult::Same {
                inherits: Invoked::none(),
            });
        };
        let own = overlay.dict(stream.dict.get(b"Resources"))?;
        let Some(data) = skip_damage(overlay.decode(&stream))? else {
            let inherits = match own {
                Some(_) => Invoked::none(),
                None => Invoked::Any,
            };
            return Ok(FormResult::Same { inherits });
        };
        let items = content::parse(&data, overlay.limits())?;
        let resources = own.clone().unwrap_or_else(|| parent_resources.clone());
        self.stack.push(r);
        let outcome = self.redact(overlay, items, resources, ctm, regions);
        self.stack.pop();
        let outcome = outcome?;
        let result = if outcome.changed || self.holds_pattern(&data) {
            let mut dict = stream.dict.clone();
            let inherits = if own.is_some() || outcome.resources != *parent_resources {
                dict.insert("Resources", Object::Dict(outcome.resources));
                Invoked::none()
            } else {
                outcome.invoked
            };
            let copy = overlay.add(Node::Stream(encoded(dict, &outcome.items)?))?;
            self.redacted.insert(copy);
            self.copies.insert(r, copy);
            FormResult::Changed {
                copy,
                boxes: outcome.boxes,
                inherits,
            }
        } else {
            let inherits = match own {
                Some(_) => Invoked::none(),
                None => outcome.invoked,
            };
            FormResult::Same { inherits }
        };
        self.forms.insert(key, result.clone());
        Ok(result)
    }

    pub(crate) fn appearance(&mut self, overlay: &mut Overlay<'_, '_>, r: ObjRef) -> Result<()> {
        if let FormResult::Changed { copy, .. } =
            self.redacted_form(overlay, r, Matrix::IDENTITY, &Dict::new(), &[])?
        {
            let node = overlay.get(copy)?;
            overlay.set(r, node);
            self.copies.remove(&r);
        }
        Ok(())
    }
}

fn prune(overlay: &Overlay<'_, '_>, resources: &mut Dict, invoked: &Invoked) -> Result<()> {
    let Invoked::Names(names) = invoked else {
        return Ok(());
    };
    for category in [&b"XObject"[..], b"Shading"] {
        let Some(named) = overlay.dict(resources.get(category))? else {
            continue;
        };
        let mut kept = Dict::new();
        for (name, value) in named.iter() {
            if names.contains(&(category, name.clone())) {
                kept.insert(name.clone(), value.clone());
            }
        }
        if kept.len() == named.len() {
            continue;
        }
        if kept.is_empty() {
            resources.remove(category);
        } else {
            resources.insert(Name::new(category), Object::Dict(kept));
        }
    }
    Ok(())
}

pub(crate) fn encoded(mut dict: Dict, items: &[Item]) -> Result<Stream> {
    let mut data = Vec::new();
    content::write(items, &mut data);
    for key in [&b"Filter"[..], b"DecodeParms", b"Length", b"DL"] {
        dict.remove(key);
    }
    dict.insert("Filter", Object::Name(Name::from("FlateDecode")));
    Ok(Stream::owned(dict, flate_encode(&data)?))
}

fn is_path_op(item: &Item) -> bool {
    matches!(item, Item::Op { operator, .. } if PATH_OPERATORS.contains(&operator.as_slice()))
}

fn fresh_name(overlay: &Overlay<'_, '_>, resources: &Dict, name: &Name) -> Result<Name> {
    let xobjects = overlay.dict(resources.get(b"XObject"))?.unwrap_or_default();
    let base = String::from_utf8_lossy(name.as_bytes()).into_owned();
    Ok((0usize..)
        .map(|index| Name::from(format!("{base}R{index}").as_str()))
        .find(|candidate| xobjects.get(candidate.as_bytes()).is_none())
        .unwrap_or_else(|| name.clone()))
}

fn text_items(item: &Item, glyphs: &[Glyph], gone: &[bool]) -> Vec<Item> {
    let Item::Op { operands, operator } = item else {
        return vec![item.clone()];
    };
    let array = |part: usize, string: &PdfString, out: &mut Vec<Object>| {
        let mut run = Vec::new();
        for (glyph, &gone) in glyphs
            .iter()
            .zip(gone)
            .filter(|(glyph, _)| glyph.part == part)
        {
            if gone {
                if !run.is_empty() {
                    out.push(Object::String(PdfString {
                        bytes: std::mem::take(&mut run),
                        form: string.form,
                    }));
                }
                out.push(number(glyph.tj_advance));
            } else {
                run.extend_from_slice(&string.bytes[glyph.bytes.clone()]);
            }
        }
        if !run.is_empty() {
            out.push(Object::String(PdfString {
                bytes: run,
                form: string.form,
            }));
        }
    };
    let mut parts = Vec::new();
    let mut before = Vec::new();
    match (operator.as_slice(), operands.as_slice()) {
        (b"TJ", [Object::Array(elements)]) => {
            for (part, element) in elements.iter().enumerate() {
                match element {
                    Object::String(string) => array(part, string, &mut parts),
                    other => parts.push(other.clone()),
                }
            }
        }
        (b"Tj", [Object::String(string)]) => array(0, string, &mut parts),
        (b"'", [Object::String(string)]) => {
            before.push(Item::op(b"T*", Vec::new()));
            array(0, string, &mut parts);
        }
        (b"\"", [word, char_spacing, Object::String(string)]) => {
            before.push(Item::op(b"Tw", vec![word.clone()]));
            before.push(Item::op(b"Tc", vec![char_spacing.clone()]));
            before.push(Item::op(b"T*", Vec::new()));
            array(2, string, &mut parts);
        }
        _ => return vec![item.clone()],
    }
    before.push(Item::op(b"TJ", vec![Object::Array(parts)]));
    before
}
