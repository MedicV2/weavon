use crate::content::{self, Item};
use crate::error::{CosError, Result, skip_damage};
use crate::limits::{CosLimits, Limit};
use crate::object::{Dict, Name, ObjRef, Object};
use crate::overlay::{Node, Overlay, Stream};
use crate::pages::Page;

pub(crate) struct PageEdit {
    pub(crate) r: ObjRef,
    pub(crate) dict: Dict,
    resources: Dict,
    under: Vec<u8>,
    over: Vec<u8>,
}

impl PageEdit {
    pub(crate) fn new(overlay: &Overlay<'_, '_>, page: &Page) -> Result<Self> {
        let dict = match overlay.changed(page.r) {
            Some(Node::Object(Object::Dict(dict))) => dict.clone(),
            _ => page.dict.clone(),
        };
        let value = dict
            .get(b"Resources")
            .or_else(|| page.inherited(b"Resources"));
        let resources = overlay.dict(value)?.unwrap_or_default();
        Ok(PageEdit {
            r: page.r,
            dict,
            resources,
            under: Vec::new(),
            over: Vec::new(),
        })
    }

    pub(crate) fn add_resource(
        &mut self,
        overlay: &Overlay<'_, '_>,
        category: &str,
        prefix: &str,
        value: Object,
    ) -> Result<Name> {
        let mut named = overlay
            .dict(self.resources.get(category.as_bytes()))?
            .unwrap_or_default();
        let name = (0usize..)
            .map(|index| Name::from(format!("{prefix}{index}").as_str()))
            .find(|name| named.get(name.as_bytes()).is_none())
            .unwrap_or_else(|| Name::from(prefix));
        named.insert(name.clone(), value);
        self.resources.insert(category, Object::Dict(named));
        Ok(name)
    }

    pub(crate) fn draw_under(&mut self, bytes: &[u8]) {
        self.under.extend_from_slice(bytes);
    }

    pub(crate) fn draw_over(&mut self, bytes: &[u8]) {
        self.over.extend_from_slice(bytes);
    }

    /// Puts the content of the page between `q` and `Q`, so the graphics
    /// state that the page leaves does not change the new content. A page
    /// whose content has more `Q` than `q`, or more `q` than `Q`, gets
    /// more of them (ISO 32000-1, 8.4.2).
    pub(crate) fn finish(mut self, overlay: &mut Overlay<'_, '_>) -> Result<()> {
        let streams = content_refs(overlay, self.dict.get(b"Contents"))?;
        let (mut depth, mut lowest) = (0i64, 0i64);
        for &r in &streams {
            overlay.limits().check()?;
            let Some((_, stream)) = overlay.stream(Some(&Object::Ref(r)))? else {
                continue;
            };
            let Some(data) = skip_damage(overlay.decode(&stream))? else {
                continue;
            };
            let Some(items) = skip_damage(content::parse(&data, overlay.limits()))? else {
                continue;
            };
            for item in &items {
                if let Item::Op { operator, .. } = item {
                    match operator.as_slice() {
                        b"q" => depth += 1,
                        b"Q" => depth -= 1,
                        _ => continue,
                    }
                    lowest = lowest.min(depth);
                }
            }
        }
        let pushes = 1 + usize::try_from(-lowest).unwrap_or(0);
        let pops = usize::try_from(pushes as i64 + depth).unwrap_or(1).max(1);
        let mut before = Vec::new();
        if !self.under.is_empty() {
            before.extend_from_slice(b"q\n");
            before.extend_from_slice(&self.under);
            before.extend_from_slice(b"Q\n");
        }
        before.extend(b"q\n".repeat(pushes));
        let mut after = b"\n".to_vec();
        after.extend(b"Q\n".repeat(pops));
        after.extend_from_slice(&self.over);
        let mut contents = vec![Object::Ref(add_content(overlay, before)?)];
        contents.extend(streams.into_iter().map(Object::Ref));
        contents.push(Object::Ref(add_content(overlay, after)?));
        self.dict.insert("Contents", Object::Array(contents));
        self.dict.insert("Resources", Object::Dict(self.resources));
        overlay.set_object(self.r, Object::Dict(self.dict));
        Ok(())
    }
}

fn add_content(overlay: &mut Overlay<'_, '_>, data: Vec<u8>) -> Result<ObjRef> {
    overlay.add(Node::Stream(Stream::owned(Dict::new(), data)))
}

/// Appends one content stream of a page and a line end to `data`. The
/// streams of a `/Contents` array split the content at any token boundary,
/// so a page reads them as one, inside `max_decoded_len` (ISO 32000-1,
/// 7.8.2).
pub(crate) fn join_content(data: &mut Vec<u8>, part: &[u8], limits: &CosLimits) -> Result<()> {
    if data.len() as u64 + part.len() as u64 + 1 > limits.max_decoded_len {
        return Err(CosError::Limit(Limit::DecodedLen));
    }
    data.extend_from_slice(part);
    data.push(b'\n');
    Ok(())
}

/// Returns the content streams of a `/Contents` value, which is a stream
/// or an array of streams (ISO 32000-1, Table 30).
pub(crate) fn content_refs(
    overlay: &Overlay<'_, '_>,
    value: Option<&Object>,
) -> Result<Vec<ObjRef>> {
    Ok(match value {
        Some(Object::Ref(r)) => match skip_damage(overlay.get(*r))? {
            Some(Node::Stream(_)) => vec![*r],
            Some(Node::Object(Object::Array(items))) => {
                items.iter().filter_map(Object::as_reference).collect()
            }
            _ => Vec::new(),
        },
        Some(Object::Array(items)) => items.iter().filter_map(Object::as_reference).collect(),
        _ => Vec::new(),
    })
}
