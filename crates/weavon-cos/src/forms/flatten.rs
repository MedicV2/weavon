use std::collections::BTreeSet;

use crate::content;
use crate::error::{CosError, Result};
use crate::forms::fill::{refresh, update};
use crate::forms::{FieldKind, FieldTree, TerminalField, has_signature};
use crate::geometry::{Bounds, Matrix};
use crate::object::{Dict, Name, ObjRef, Object};
use crate::overlay::{Node, Overlay};
use crate::page_edit::PageEdit;

/// Bits of the `/F` entry of an annotation (ISO 32000-1, Table 165).
const HIDDEN: i64 = 1 << 1;
const NO_VIEW: i64 = 1 << 5;

pub(crate) fn flatten(
    overlay: &mut Overlay<'_, '_>,
    tree: &FieldTree,
    signatures: bool,
    drawn: &BTreeSet<ObjRef>,
) -> Result<()> {
    if !signatures && has_signature(overlay, Some(tree))? {
        return Err(CosError::Invalid(
            "a flatten breaks the signature of the document",
        ));
    }
    let regenerate = tree.form.get(b"NeedAppearances").and_then(Object::as_bool) == Some(true);
    for field in &tree.fields {
        overlay.limits().check()?;
        if matches!(field.kind, FieldKind::Text | FieldKind::Choice)
            && !drawn.contains(&field.r)
            && (regenerate || !has_appearances(overlay, field)?)
        {
            refresh(overlay, tree, field)?;
        }
    }
    let widgets: BTreeSet<ObjRef> = tree
        .fields
        .iter()
        .flat_map(|field| field.widgets.iter().copied())
        .collect();
    let resources = tree.form.get(b"DR").cloned();
    for page in overlay.doc().pages()? {
        overlay.limits().check()?;
        let mut edit = PageEdit::new(overlay, &page)?;
        let annots = overlay.array(edit.dict.get(b"Annots"))?.unwrap_or_default();
        if !annots
            .iter()
            .any(|annot| annot.as_reference().is_some_and(|r| widgets.contains(&r)))
        {
            continue;
        }
        let mut kept = Vec::with_capacity(annots.len());
        for annot in annots {
            match annot.as_reference() {
                Some(r) if widgets.contains(&r) => burn(overlay, &mut edit, r, resources.as_ref())?,
                _ => kept.push(annot),
            }
        }
        if kept.is_empty() {
            edit.dict.remove(b"Annots");
        } else {
            edit.dict.insert("Annots", Object::Array(kept));
        }
        edit.finish(overlay)?;
    }
    let nodes: Vec<ObjRef> = tree.fields.iter().map(|field| field.r).collect();
    prune_field_tree(overlay, tree, &nodes)
}

fn has_appearances(overlay: &Overlay<'_, '_>, field: &TerminalField) -> Result<bool> {
    for &widget in &field.widgets {
        let dict = overlay
            .dict(Some(&Object::Ref(widget)))?
            .unwrap_or_default();
        let normal = overlay
            .dict(dict.get(b"AP"))?
            .and_then(|ap| ap.get(b"N").cloned());
        if overlay.stream(normal.as_ref())?.is_none() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Draws the normal appearance of `widget` over the page content, mapped
/// onto the `/Rect` of the widget as ISO 32000-1, 12.5.5 tells. A hidden
/// widget draws nothing.
fn burn(
    overlay: &mut Overlay<'_, '_>,
    edit: &mut PageEdit,
    widget: ObjRef,
    resources: Option<&Object>,
) -> Result<()> {
    let dict = overlay
        .dict(Some(&Object::Ref(widget)))?
        .unwrap_or_default();
    if dict.get_int(b"F").unwrap_or(0) & (HIDDEN | NO_VIEW) != 0 {
        return Ok(());
    }
    let normal = overlay
        .dict(dict.get(b"AP"))?
        .and_then(|ap| ap.get(b"N").cloned());
    let found = match overlay.stream(normal.as_ref())? {
        Some(found) => Some(found),
        None => match (overlay.dict(normal.as_ref())?, dict.get_name(b"AS")) {
            (Some(states), Some(state)) => overlay.stream(states.get(state.as_bytes()))?,
            _ => None,
        },
    };
    let Some((r, mut stream)) = found else {
        return Ok(());
    };
    let rect = overlay
        .array(dict.get(b"Rect"))?
        .and_then(|rect| Bounds::from_objects(&rect));
    let bbox = overlay
        .array(stream.dict.get(b"BBox"))?
        .and_then(|bbox| Bounds::from_objects(&bbox));
    let (Some(rect), Some(bbox)) = (rect, bbox) else {
        return Ok(());
    };
    let matrix = overlay
        .array(stream.dict.get(b"Matrix"))?
        .and_then(|matrix| Matrix::from_objects(&matrix))
        .unwrap_or(Matrix::IDENTITY);
    let shown = matrix.bounds(bbox);
    if shown.width() <= 0.0 || shown.height() <= 0.0 || rect.width() <= 0.0 || rect.height() <= 0.0
    {
        return Ok(());
    }
    let fit = Matrix::translate(-shown.x0, -shown.y0)
        .then(Matrix::scale(
            rect.width() / shown.width(),
            rect.height() / shown.height(),
        ))
        .then(Matrix::translate(rect.x0, rect.y0));
    if !fit.is_finite() {
        return Ok(());
    }
    if !stream.dict.has_name(b"Subtype", b"Form") || stream.dict.get(b"Resources").is_none() {
        stream
            .dict
            .insert("Type", Object::Name(Name::from("XObject")));
        stream
            .dict
            .insert("Subtype", Object::Name(Name::from("Form")));
        if stream.dict.get(b"Resources").is_none()
            && let Some(resources) = resources
        {
            stream.dict.insert("Resources", resources.clone());
        }
        overlay.set(r, Node::Stream(stream));
    }
    let name = edit.add_resource(overlay, "XObject", "Fm", Object::Ref(r))?;
    let mut drawn = Vec::new();
    let layer = match dict.get(b"OC") {
        Some(group) => Some(edit.add_resource(overlay, "Properties", "OC", group.clone())?),
        None => None,
    };
    if let Some(layer) = &layer {
        drawn.extend(content::op_bytes(
            b"BDC",
            &[Object::Name(Name::from("OC")), Object::Name(layer.clone())],
        ));
    }
    drawn.extend_from_slice(b"q\n");
    drawn.extend(content::op_bytes(b"cm", &fit.to_objects()));
    drawn.extend(content::op_bytes(b"Do", &[Object::Name(name)]));
    drawn.extend_from_slice(b"Q\n");
    if layer.is_some() {
        drawn.extend_from_slice(b"EMC\n");
    }
    edit.draw_over(&drawn);
    Ok(())
}

pub(crate) fn prune_field_tree(
    overlay: &mut Overlay<'_, '_>,
    tree: &FieldTree,
    nodes: &[ObjRef],
) -> Result<()> {
    let mut roots = overlay.array(tree.form.get(b"Fields"))?.unwrap_or_default();
    let mut gone = BTreeSet::new();
    for &node in nodes {
        overlay.limits().check()?;
        let mut current = node;
        loop {
            gone.insert(current);
            let Some(&Some(parent)) = tree.parents.get(&current) else {
                roots.retain(|root| root.as_reference() != Some(current));
                break;
            };
            let dict = overlay
                .dict(Some(&Object::Ref(parent)))?
                .unwrap_or_default();
            let mut kids = overlay.array(dict.get(b"Kids"))?.unwrap_or_default();
            kids.retain(|kid| kid.as_reference() != Some(current));
            if !kids.is_empty() {
                update(overlay, parent, |dict| {
                    dict.insert("Kids", Object::Array(kids));
                })?;
                break;
            }
            current = parent;
        }
    }
    let root = overlay.root()?;
    if roots.is_empty() {
        return update(overlay, root, |catalog| {
            catalog.remove(b"AcroForm");
        });
    }
    let order = overlay.array(tree.form.get(b"CO"))?;
    let change = |form: &mut Dict| {
        form.insert("Fields", Object::Array(roots));
        form.remove(b"XFA");
        form.remove(b"NeedAppearances");
        if let Some(mut order) = order {
            order.retain(|item| item.as_reference().is_none_or(|r| !gone.contains(&r)));
            form.insert("CO", Object::Array(order));
        }
    };
    match tree.form_ref {
        Some(form) => update(overlay, form, change),
        None => update(overlay, root, |catalog| {
            if let Some(Object::Dict(form)) = catalog.get(b"AcroForm") {
                let mut form = form.clone();
                change(&mut form);
                catalog.insert("AcroForm", Object::Dict(form));
            }
        }),
    }
}
