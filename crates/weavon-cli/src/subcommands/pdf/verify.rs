use weavon::{Result, byte_source::SliceSource};
use weavon_cos::{CosDoc, Indirect, Object, Page, PageRange, Rect, StreamRef};

use super::edit::{Edit, failed, invalid};
use super::{forms, redact};

pub(super) fn verify(
    op: &Edit<'_>,
    docs: &[CosDoc<'_>],
    output: &CosDoc<'_>,
    sources: &[SliceSource<Vec<u8>>],
    saved: &[u8],
) -> Result<()> {
    let pages = output.pages().map_err(failed)?;
    let doc = &docs[0];
    if pages.is_empty() {
        return Err(invalid());
    }
    match op {
        Edit::Extract(_) | Edit::Merge | Edit::Repair => {
            return copied(op, docs, output, &pages, sources, saved);
        }
        Edit::Optimize => return optimized(doc, output, &sources[0].0, saved),
        Edit::Redact(targets) => {
            if pages.len() != doc.pages().map_err(failed)?.len() {
                return Err(invalid());
            }
            if let Some(lines) = redact::findings(&SliceSource(saved), targets).map_err(failed)? {
                return Err(failed(weavon::ast::join_text!(
                    "The redacted PDF did not pass verification. Nothing was written.\n",
                    lines
                )));
            }
            return Ok(());
        }
        _ => {}
    }
    let before = doc.pages().map_err(failed)?;
    let count = before.len();
    if pages.len() != count
        || !saved.starts_with(&sources[0].0)
        || output.revisions().len() != doc.revisions().len() + 1
    {
        return Err(invalid());
    }
    match op {
        Edit::Rotate(range, rotation) => {
            for i in range.resolve(count).map_err(failed)? {
                if pages[i].dict.get_int(b"Rotate") != Some(rotation.degrees()) {
                    return Err(invalid());
                }
            }
        }
        Edit::Crop(range, rect) => {
            for i in range.resolve(count).map_err(failed)? {
                let wanted = rect
                    .intersect(box_of(doc, &before[i], b"MediaBox")?)
                    .ok_or_else(invalid)?;
                let found = box_of(output, &pages[i], b"CropBox")?;
                if wanted
                    .coords()
                    .iter()
                    .zip(found.coords())
                    .any(|(a, b)| (a - b).abs() > 0.000051)
                {
                    return Err(invalid());
                }
            }
        }
        Edit::Info(key, text) => {
            let info = output
                .get_object(output.info().ok_or_else(invalid)?)
                .map_err(failed)?;
            let value = info
                .dict()
                .and_then(|d| d.get(key.name().as_bytes()))
                .and_then(Object::as_string)
                .ok_or_else(invalid)?;
            if value.to_text() != *text {
                return Err(invalid());
            }
        }
        Edit::Reorder(_) => copied(op, docs, output, &pages, sources, saved)?,
        Edit::Fill { values, flatten } => forms::confirm(doc, output, values, *flatten)?,
        Edit::Stamp(range, _) => stamped(doc, output, range, &sources[0].0, saved)?,
        _ => {}
    }
    Ok(())
}

fn copied(
    op: &Edit<'_>,
    docs: &[CosDoc<'_>],
    output: &CosDoc<'_>,
    pages: &[Page],
    sources: &[SliceSource<Vec<u8>>],
    saved: &[u8],
) -> Result<()> {
    let mut written = pages.iter();
    for (doc, source) in docs.iter().zip(sources) {
        let input = doc.pages().map_err(failed)?;
        let order = match op {
            Edit::Extract(range) | Edit::Reorder(range) => {
                range.resolve(input.len()).map_err(failed)?
            }
            _ => (0..input.len()).collect(),
        };
        for i in order {
            let page = written.next().ok_or_else(invalid)?;
            if streams(doc, &input[i], &source.0)? != streams(output, page, saved)? {
                return Err(invalid());
            }
        }
    }
    if written.next().is_some() {
        return Err(invalid());
    }
    Ok(())
}

fn stamped(
    doc: &CosDoc<'_>,
    output: &CosDoc<'_>,
    range: &PageRange,
    source: &[u8],
    saved: &[u8],
) -> Result<()> {
    let before = doc.pages().map_err(failed)?;
    let after = output.pages().map_err(failed)?;
    let selected = range.resolve(before.len()).map_err(failed)?;
    for (i, (old, new)) in before.iter().zip(&after).enumerate() {
        let old = streams(doc, old, source)?;
        let new = streams(output, new, saved)?;
        let kept = if selected.contains(&i) {
            new.len() > old.len() && (old.is_empty() || new.windows(old.len()).any(|w| w == old))
        } else {
            new == old
        };
        if !kept {
            return Err(invalid());
        }
    }
    let tree = |doc: &CosDoc<'_>| -> Result<Option<Object>> {
        let catalog = doc
            .get_object(doc.root().ok_or_else(invalid)?)
            .map_err(failed)?;
        Ok(catalog
            .dict()
            .and_then(|dict| dict.get(b"StructTreeRoot"))
            .cloned())
    };
    if tree(doc)? != tree(output)? {
        return Err(invalid());
    }
    Ok(())
}

fn optimized(doc: &CosDoc<'_>, output: &CosDoc<'_>, source: &[u8], saved: &[u8]) -> Result<()> {
    let before = doc.pages().map_err(failed)?;
    let after = output.pages().map_err(failed)?;
    if before.len() != after.len() {
        return Err(invalid());
    }
    for (old, new) in before.iter().zip(&after) {
        let old = contents(doc, old)?;
        let new = contents(output, new)?;
        if old.len() != new.len() {
            return Err(invalid());
        }
        for (a, b) in old.iter().zip(&new) {
            if raw(source, a)? != raw(saved, b)?
                && doc.decode_stream(a).map_err(failed)?
                    != output.decode_stream(b).map_err(failed)?
            {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

fn streams<'a>(doc: &CosDoc<'_>, page: &Page, bytes: &'a [u8]) -> Result<Vec<&'a [u8]>> {
    contents(doc, page)?
        .iter()
        .map(|stream| raw(bytes, stream))
        .collect()
}

fn raw<'a>(bytes: &'a [u8], stream: &StreamRef) -> Result<&'a [u8]> {
    let start = usize::try_from(stream.data_offset).map_err(failed)?;
    let len = usize::try_from(stream.data_len).map_err(failed)?;
    bytes
        .get(start..start.saturating_add(len))
        .ok_or_else(invalid)
}

fn contents(doc: &CosDoc<'_>, page: &Page) -> Result<Vec<StreamRef>> {
    let Some(contents) = page.get(b"Contents") else {
        return Ok(Vec::new());
    };
    match doc.resolve(contents).map_err(failed)? {
        Indirect::Stream(stream) => Ok(vec![stream]),
        Indirect::Object(Object::Null) => Ok(Vec::new()),
        Indirect::Object(Object::Array(items)) => {
            let mut streams = Vec::new();
            for item in items {
                let Indirect::Stream(stream) = doc.resolve(&item).map_err(failed)? else {
                    return Err(invalid());
                };
                streams.push(stream);
            }
            Ok(streams)
        }
        _ => Err(invalid()),
    }
}

fn box_of(doc: &CosDoc<'_>, page: &Page, key: &[u8]) -> Result<Rect> {
    weavon_cos::rect_of(doc, page.get(key).ok_or_else(invalid)?)
        .map_err(failed)?
        .ok_or_else(invalid)
}
