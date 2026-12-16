//! The `TN.DocumentArchive` lists the sheets in order (field 1). A
//! `TN.SheetArchive` has the sheet name (field 1), and reaches each table
//! model through its drawable, a `TST.TableInfoArchive`.

use weavon_ast::{Attr, Block};
use weavon_plugin_sdk::Failure;

use crate::render::DocumentWriter;
use crate::store::{ObjectId, Store, types};
use crate::table::{TableName, table};
use crate::text::inlines;

const SHEET_TABLE_DEPTH: usize = 2;

fn sheets(store: &Store) -> Result<Vec<ObjectId>, Failure> {
    let mut listed = Vec::new();
    let document = store
        .of_type(types::TN_DOCUMENT)
        .next()
        .and_then(|(id, _)| store.message(id, types::TN_DOCUMENT));
    if let Some(document) = document {
        for sheet in document.messages(1) {
            if let Some(id) = sheet?.uint(1)?
                && store.message(id, types::TN_SHEET).is_some()
            {
                listed.push(id);
            }
        }
    }
    if listed.is_empty() {
        listed = store.of_type(types::TN_SHEET).map(|(id, _)| id).collect();
    }
    Ok(listed)
}

/// Returns `true` when `document` has a sheet, which no Pages or Keynote
/// document has.
pub(crate) fn is_numbers(store: &Store, document: usize) -> bool {
    store.in_file(document, types::TN_SHEET).next().is_some()
}

pub(crate) fn write(doc: &mut DocumentWriter<'_>, store: &Store) -> Result<(), Failure> {
    for (number, sheet) in sheets(store)?.into_iter().enumerate() {
        let name = match store.message(sheet, types::TN_SHEET) {
            Some(sheet) => sheet.string(1)?,
            None => None,
        };
        match name {
            Some(name) => doc.block(&Block::header(1, Attr::default(), inlines(name)?))?,
            None => {
                let name = inlines(&format!("Sheet {}", number + 1))?;
                doc.placeholder(Block::header(1, Attr::default(), name))?;
            }
        }
        let tables = store.reach(
            store.refs(sheet),
            types::TST_TABLE_MODEL,
            SHEET_TABLE_DEPTH,
            |object| !matches!(object.kind, types::TN_DOCUMENT | types::TN_SHEET),
        );
        for model in tables {
            if let Some(block) = table(store, model, TableName::Caption)? {
                doc.block(&block)?;
            }
        }
    }
    Ok(())
}
