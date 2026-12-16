//! A paragraph style is a `TSWP.ParagraphStyleArchive`. Its field 1 is a
//! `TSS.StyleArchive` with the style name (field 1) and a reference to the
//! parent style (field 3). A style without a name takes the name of its
//! parent.
//!
//! An attachment reaches its table through the drawable of the attachment
//! (a `TST.TableInfoArchive`) and its table model.

use std::collections::BTreeSet;

use weavon_plugin_sdk::Failure;

use crate::render::DocumentWriter;
use crate::store::{ObjectId, Store, types};
use crate::table::{TableName, table};
use crate::text::{KIND_BODY, KIND_TEXT_BOX, ParagraphWriter, Storage};

const ATTACHMENT_TABLE_DEPTH: usize = 2;
const MAX_STYLE_DEPTH: usize = 16;
const MAX_HEADING_LEVEL: i64 = 6;

fn heading_level(store: &Store, style: ObjectId) -> Result<Option<i64>, Failure> {
    let mut id = style;
    for _ in 0..MAX_STYLE_DEPTH {
        let Some(style) = store.message(id, types::TSWP_PARAGRAPH_STYLE) else {
            return Ok(None);
        };
        let Some(style) = style.message(1)? else {
            return Ok(None);
        };
        if let Some(name) = style.string(1)? {
            return Ok(level_of(name));
        }
        let Some(parent) = style.reference(3)? else {
            return Ok(None);
        };
        id = parent;
    }
    Ok(None)
}

fn level_of(name: &str) -> Option<i64> {
    match name {
        "Title" | "Heading" => Some(1),
        _ => name
            .strip_prefix("Heading ")?
            .parse()
            .ok()
            .filter(|level| (1..=MAX_HEADING_LEVEL).contains(level)),
    }
}

pub(crate) fn write(
    doc: &mut DocumentWriter<'_>,
    store: &Store,
    document: Option<usize>,
) -> Result<(), Failure> {
    let mut storages = Vec::new();
    for (_, object) in document
        .into_iter()
        .flat_map(|file| store.in_file(file, types::TSWP_STORAGE))
    {
        let storage = Storage::read(object.payload())?;
        if matches!(storage.kind, KIND_BODY | KIND_TEXT_BOX) {
            storages.push(storage);
        }
    }
    storages.sort_by_key(|storage| storage.kind != KIND_BODY);

    let mut placed = BTreeSet::new();
    for storage in &storages {
        let mut writer = ParagraphWriter {
            doc: &mut *doc,
            heading_level_of: |style| heading_level(store, style),
            attachment_block_of: |attachment| {
                let found = store.reach(
                    &[attachment],
                    types::TST_TABLE_MODEL,
                    ATTACHMENT_TABLE_DEPTH,
                    |_| true,
                );
                match found.first() {
                    Some(model) if placed.insert(*model) => table(store, *model, TableName::Hidden),
                    _ => Ok(None),
                }
            },
        };
        writer.write(storage)?;
    }
    for (id, _) in store.of_type(types::TST_TABLE_MODEL) {
        if placed.contains(&id) {
            continue;
        }
        if let Some(block) = table(store, id, TableName::Hidden)? {
            doc.block(&block)?;
        }
    }
    Ok(())
}
