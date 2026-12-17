mod appearance;
mod fill;
pub(crate) mod flatten;
pub(crate) mod merge;

use std::collections::{BTreeMap, BTreeSet};

pub use fill::{FillOptions, FillValue, fill_form};

use crate::doc::CosDoc;
use crate::edit::Rect;
use crate::error::{CosError, Result};
use crate::geometry::Bounds;
use crate::limits::Limit;
use crate::object::{Dict, Name, ObjRef, Object};
use crate::overlay::{Node, Overlay};
use crate::text;

/// The type of a form field (ISO 32000-1, 12.7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FieldKind {
    /// A text field.
    Text,
    /// A check box.
    Checkbox,
    /// A group of radio buttons.
    Radio,
    /// A push button, which holds no value.
    Button,
    /// A list box or a combo box.
    Choice,
    /// A signature field.
    Signature,
}

/// The value of a form field.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FieldValue {
    /// The text of a text field or of a combo box.
    Text(String),
    /// The state of a check box or of a group of radio buttons, such as
    /// `Yes` or `Off`.
    State(String),
    /// The selected options of a list box.
    Choices(Vec<String>),
    /// The signature dictionary of a signed signature field.
    Signed,
}

/// A widget annotation of a form field.
#[derive(Debug, Clone, PartialEq)]
pub struct Widget {
    /// The 1-based number of the page whose `/Annots` holds the widget.
    pub page: Option<usize>,
    /// The `/Rect` of the widget.
    pub rect: Option<Rect>,
    /// The name of the on state of a check box or a radio button.
    pub state: Option<String>,
}

/// A value that a field takes: an option of a choice field, or an on state
/// of a check box or a radio group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldOption {
    /// The value that [`fill_form`] takes and that `/V` holds.
    pub value: String,
    /// The text that a viewer shows for an option of a choice field, when it
    /// differs from the value (ISO 32000-1, Table 231).
    pub label: Option<String>,
}

/// A terminal form field, which is a field whose kids are widgets.
#[derive(Debug, Clone, PartialEq)]
pub struct FormField {
    /// The full name, which joins the `/T` of the field and of its
    /// ancestors with periods.
    pub name: String,
    /// The type of the field.
    pub kind: FieldKind,
    /// The `/V` of the field or of its nearest ancestor that sets it.
    pub value: Option<FieldValue>,
    /// The values that [`fill_form`] takes for the field. These are the
    /// options of a choice field, or the on states of a check box or a radio
    /// group.
    pub options: Vec<FieldOption>,
    /// The widgets of the field.
    pub widgets: Vec<Widget>,
    /// The field takes no change from a user (`/Ff` bit 1, ISO 32000-1,
    /// Table 221), so [`fill_form`] refuses a value for it.
    pub read_only: bool,
    /// The field must have a value when the form is submitted (`/Ff` bit 2,
    /// ISO 32000-1, Table 221).
    pub required: bool,
}

/// Returns each terminal field of the interactive form of `doc`, in the
/// order of the field tree. A file with no `/AcroForm` has no field.
///
/// # Errors
///
/// [`CosError::Cycle`] when a field is its own ancestor,
/// [`CosError::Limit`] when the field tree passes
/// [`CosLimits::max_depth`](crate::CosLimits::max_depth), and the errors
/// of [`CosDoc::pages`].
pub fn list_form_fields(doc: &CosDoc<'_>) -> Result<Vec<FormField>> {
    let overlay = Overlay::new(doc);
    let Some(tree) = FieldTree::read(&overlay)? else {
        return Ok(Vec::new());
    };
    let pages = annotation_pages(&overlay)?;
    let mut out = Vec::with_capacity(tree.fields.len());
    for field in &tree.fields {
        overlay.limits().check()?;
        let mut widgets = Vec::with_capacity(field.widgets.len());
        for &widget in &field.widgets {
            let dict = overlay
                .dict(Some(&Object::Ref(widget)))?
                .unwrap_or_default();
            widgets.push(Widget {
                page: pages.get(&widget).copied(),
                rect: overlay
                    .array(dict.get(b"Rect"))?
                    .and_then(|rect| Bounds::from_objects(&rect))
                    .and_then(|b| Rect::new(b.x0, b.y0, b.x1, b.y1)),
                state: on_state(&overlay, &dict)?,
            });
        }
        let options = match field.kind {
            FieldKind::Choice => choice_options(&overlay, field)?
                .into_iter()
                .map(|option| FieldOption {
                    label: (option.display != option.export).then_some(option.display),
                    value: option.export,
                })
                .collect(),
            FieldKind::Checkbox | FieldKind::Radio => {
                let mut states: Vec<String> =
                    widgets.iter().filter_map(|w| w.state.clone()).collect();
                states.dedup();
                states
                    .into_iter()
                    .map(|value| FieldOption { value, label: None })
                    .collect()
            }
            _ => Vec::new(),
        };
        out.push(FormField {
            name: field.name.clone(),
            kind: field.kind,
            value: field_value(&overlay, field)?,
            options,
            widgets,
            read_only: field.flag(1),
            required: field.flag(2),
        });
    }
    Ok(out)
}

pub(crate) struct TerminalField {
    pub(crate) r: ObjRef,
    pub(crate) name: String,
    pub(crate) kind: FieldKind,
    pub(crate) flags: i64,
    pub(crate) widgets: Vec<ObjRef>,
    /// The inheritable entries of the field and its ancestors (ISO
    /// 32000-1, Table 220, Table 222 and Table 229).
    pub(crate) inherited: Dict,
}

impl TerminalField {
    pub(crate) fn flag(&self, bit: u32) -> bool {
        self.flags & (1 << (bit - 1)) != 0
    }

    pub(crate) fn signed(&self) -> bool {
        self.kind == FieldKind::Signature
            && matches!(self.inherited.get(b"V"), Some(Object::Dict(_)))
    }
}

const INHERITED: [&str; 6] = ["FT", "Ff", "V", "DA", "Q", "MaxLen"];

pub(crate) struct FieldTree {
    pub(crate) form_ref: Option<ObjRef>,
    pub(crate) form: Dict,
    pub(crate) fields: Vec<TerminalField>,
    pub(crate) parents: BTreeMap<ObjRef, Option<ObjRef>>,
}

impl FieldTree {
    pub(crate) fn read(overlay: &Overlay<'_, '_>) -> Result<Option<FieldTree>> {
        let catalog = overlay
            .dict(Some(&Object::Ref(overlay.root()?)))?
            .unwrap_or_default();
        let form_ref = catalog.get_ref(b"AcroForm");
        let Some(form) = overlay.dict(catalog.get(b"AcroForm"))? else {
            return Ok(None);
        };
        let mut tree = FieldTree {
            form_ref,
            form,
            fields: Vec::new(),
            parents: BTreeMap::new(),
        };
        let roots = overlay.array(tree.form.get(b"Fields"))?.unwrap_or_default();
        let mut path = BTreeSet::new();
        for root in roots.iter().filter_map(Object::as_reference) {
            tree.walk(overlay, root, None, &Dict::new(), "", &mut path)?;
        }
        Ok(Some(tree))
    }

    fn walk(
        &mut self,
        overlay: &Overlay<'_, '_>,
        r: ObjRef,
        parent: Option<ObjRef>,
        inherited: &Dict,
        prefix: &str,
        path: &mut BTreeSet<ObjRef>,
    ) -> Result<()> {
        overlay.limits().check()?;
        if !path.insert(r) {
            return Err(CosError::Cycle(r));
        }
        if path.len() > overlay.limits().max_depth {
            return Err(CosError::Limit(Limit::Depth));
        }
        let Some(dict) = overlay.dict(Some(&Object::Ref(r)))? else {
            path.remove(&r);
            return Ok(());
        };
        self.parents.insert(r, parent);
        let mut own = inherited.clone();
        for key in INHERITED {
            if let Some(value) = overlay.object(dict.get(key.as_bytes()))? {
                own.insert(key, value);
            }
        }
        let name = match overlay.object(dict.get(b"T"))? {
            Some(Object::String(part)) if prefix.is_empty() => text::decode(&part.bytes),
            Some(Object::String(part)) => format!("{prefix}.{}", text::decode(&part.bytes)),
            _ => prefix.to_owned(),
        };
        let kids = overlay.array(dict.get(b"Kids"))?.unwrap_or_default();
        let mut fields = Vec::new();
        let mut widgets = Vec::new();
        for kid in kids.iter().filter_map(Object::as_reference) {
            let Some(kid_dict) = overlay.dict(Some(&Object::Ref(kid)))? else {
                continue;
            };
            if kid_dict.get(b"T").is_none() && kid_dict.has_name(b"Subtype", b"Widget") {
                widgets.push(kid);
            } else {
                fields.push(kid);
            }
        }
        if fields.is_empty() {
            if dict.has_name(b"Subtype", b"Widget") {
                widgets.insert(0, r);
            }
            for &widget in &widgets {
                if widget != r {
                    self.parents.insert(widget, Some(r));
                }
            }
            if let Some(kind) = field_kind(&own) {
                let flags = own.get_int(b"Ff").unwrap_or(0);
                self.fields.push(TerminalField {
                    r,
                    name,
                    kind,
                    flags,
                    widgets,
                    inherited: own,
                });
            }
        } else {
            for kid in fields {
                self.walk(overlay, kid, Some(r), &own, &name, path)?;
            }
        }
        path.remove(&r);
        Ok(())
    }

    pub(crate) fn find(&self, name: &str) -> Option<&TerminalField> {
        self.fields.iter().find(|field| field.name == name)
    }

    /// Returns the `/DA` of the field, or the `/DA` of the form when the
    /// field has none (ISO 32000-1, 12.7.3.3).
    pub(crate) fn default_appearance(&self, field: &TerminalField) -> Vec<u8> {
        field
            .inherited
            .get(b"DA")
            .or_else(|| self.form.get(b"DA"))
            .and_then(Object::as_string)
            .map(|da| da.bytes.clone())
            .unwrap_or_else(|| b"/Helv 0 Tf 0 g".to_vec())
    }
}

fn field_kind(inherited: &Dict) -> Option<FieldKind> {
    let flags = inherited.get_int(b"Ff").unwrap_or(0);
    Some(match inherited.get_name(b"FT")?.as_bytes() {
        b"Tx" => FieldKind::Text,
        b"Ch" => FieldKind::Choice,
        b"Sig" => FieldKind::Signature,
        b"Btn" if flags & (1 << 16) != 0 => FieldKind::Button,
        b"Btn" if flags & (1 << 15) != 0 => FieldKind::Radio,
        b"Btn" => FieldKind::Checkbox,
        _ => return None,
    })
}

fn field_value(overlay: &Overlay<'_, '_>, field: &TerminalField) -> Result<Option<FieldValue>> {
    let Some(value) = overlay.object(field.inherited.get(b"V"))? else {
        return Ok(None);
    };
    Ok(match (field.kind, value) {
        (FieldKind::Signature, _) => Some(FieldValue::Signed),
        (_, Object::Name(state)) => Some(FieldValue::State(name_text(&state))),
        (FieldKind::Choice, Object::Array(items)) => Some(FieldValue::Choices(
            items
                .iter()
                .filter_map(Object::as_string)
                .map(|item| text::decode(&item.bytes))
                .collect(),
        )),
        (_, Object::String(text)) => Some(FieldValue::Text(text::decode(&text.bytes))),
        _ => None,
    })
}

pub(crate) fn name_text(name: &Name) -> String {
    String::from_utf8_lossy(name.as_bytes()).into_owned()
}

/// Returns the key of the normal appearances of a check box or a radio
/// button other than `/Off`, which is the name of its on state (ISO
/// 32000-1, 12.7.4.2.3).
pub(crate) fn on_state(overlay: &Overlay<'_, '_>, widget: &Dict) -> Result<Option<String>> {
    let Some(appearances) = overlay.dict(widget.get(b"AP"))? else {
        return Ok(None);
    };
    Ok(match overlay.dict(appearances.get(b"N"))? {
        Some(states) => states
            .iter()
            .map(|(name, _)| name)
            .find(|name| name.as_bytes() != b"Off")
            .map(name_text),
        None => None,
    })
}

pub(crate) struct ChoiceOption {
    pub(crate) export: String,
    pub(crate) display: String,
}

pub(crate) fn choice_options(
    overlay: &Overlay<'_, '_>,
    field: &TerminalField,
) -> Result<Vec<ChoiceOption>> {
    let dict = overlay
        .dict(Some(&Object::Ref(field.r)))?
        .unwrap_or_default();
    let items = overlay.array(dict.get(b"Opt"))?.unwrap_or_default();
    let mut options = Vec::with_capacity(items.len());
    for item in &items {
        let text_of = |item: Option<&Object>| -> Result<Option<String>> {
            Ok(match overlay.object(item)? {
                Some(Object::String(text)) => Some(text::decode(&text.bytes)),
                _ => None,
            })
        };
        let option = match overlay.object(Some(item))? {
            Some(Object::Array(pair)) => match (text_of(pair.first())?, text_of(pair.get(1))?) {
                (Some(export), Some(display)) => ChoiceOption { export, display },
                _ => continue,
            },
            Some(Object::String(text)) => {
                let text = text::decode(&text.bytes);
                ChoiceOption {
                    export: text.clone(),
                    display: text,
                }
            }
            _ => continue,
        };
        options.push(option);
    }
    Ok(options)
}

/// Returns the 1-based number of the page whose `/Annots` holds each
/// annotation. The `/P` entry of an annotation is optional, so the
/// `/Annots` arrays are the record of the page (ISO 32000-1, Table 164).
pub(crate) fn annotation_pages(overlay: &Overlay<'_, '_>) -> Result<BTreeMap<ObjRef, usize>> {
    let mut pages = BTreeMap::new();
    for (index, page) in overlay.doc().pages()?.iter().enumerate() {
        overlay.limits().check()?;
        let dict = match overlay.changed(page.r) {
            Some(Node::Object(Object::Dict(dict))) => dict.clone(),
            _ => page.dict.clone(),
        };
        for annot in overlay
            .array(dict.get(b"Annots"))?
            .unwrap_or_default()
            .iter()
            .filter_map(Object::as_reference)
        {
            pages.entry(annot).or_insert(index + 1);
        }
    }
    Ok(pages)
}

/// Tells whether a change to the file breaks a signature. A signature field
/// can hold one, and each entry of the `/Perms` of the catalog certifies the
/// document or grants usage rights with one (ISO 32000-1, 12.8).
pub(crate) fn has_signature(overlay: &Overlay<'_, '_>, tree: Option<&FieldTree>) -> Result<bool> {
    if tree.is_some_and(|tree| tree.fields.iter().any(TerminalField::signed)) {
        return Ok(true);
    }
    let catalog = overlay
        .dict(Some(&Object::Ref(overlay.root()?)))?
        .unwrap_or_default();
    Ok(overlay
        .dict(catalog.get(b"Perms"))?
        .is_some_and(|perms| !perms.is_empty()))
}

pub(crate) fn strip_signatures(overlay: &mut Overlay<'_, '_>) -> Result<()> {
    if let Some(tree) = FieldTree::read(overlay)? {
        for field in tree.fields.iter().filter(|field| field.signed()) {
            let mut node = Some(field.r);
            while let Some(r) = node {
                overlay.limits().check()?;
                let dict = overlay.dict(Some(&Object::Ref(r)))?.unwrap_or_default();
                if matches!(overlay.object(dict.get(b"V"))?, Some(Object::Dict(_))) {
                    fill::update(overlay, r, |dict| {
                        dict.remove(b"V");
                    })?;
                }
                node = tree.parents.get(&r).copied().flatten();
            }
        }
    }
    let root = overlay.root()?;
    fill::update(overlay, root, |dict| {
        dict.remove(b"Perms");
    })
}
