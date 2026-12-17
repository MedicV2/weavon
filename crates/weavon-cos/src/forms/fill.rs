use std::collections::BTreeSet;
use std::io::Write;

use crate::doc::CosDoc;
use crate::error::{CosError, Result};
use crate::forms::appearance::{Shown, check_appearances, text_appearance};
use crate::forms::{FieldKind, FieldTree, TerminalField, choice_options, flatten, on_state};
use crate::geometry::Bounds;
use crate::object::{Dict, Name, ObjRef, Object};
use crate::overlay::{Node, Overlay};
use crate::text::{self, text_string};

/// A value that [`fill_form`] sets on a field.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FillValue {
    /// The text of a text field or of a combo box that takes any text.
    Text(String),
    /// Turns a check box on or off. `true` turns on a radio group whose
    /// buttons share one on state, when one button has it or the buttons
    /// turn on in unison.
    Checked(bool),
    /// The on state of a check box or a radio button, or one option of a
    /// choice field.
    Select(String),
    /// The options of a list box that takes more than one selection.
    SelectMany(Vec<String>),
}

/// How [`fill_form`] treats the form after the new values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FillOptions {
    /// Draws the appearance of each widget into the content of its page,
    /// then removes the widgets and the fields.
    pub flatten: bool,
    /// Also flattens the signature fields that hold a signature. Without
    /// this option a flatten refuses a form with a signature, a certified
    /// document and a document with usage rights, because the new page
    /// content breaks the signature.
    pub flatten_signatures: bool,
}

impl FillOptions {
    /// Returns the options that flatten the form after the fill.
    pub fn flatten() -> Self {
        FillOptions {
            flatten: true,
            flatten_signatures: false,
        }
    }
}

/// Bits of the `/Ff` entry (ISO 32000-1, Table 221, Table 226, Table 228
/// and Table 230).
const READ_ONLY: u32 = 1;
const MULTILINE: u32 = 13;
const PASSWORD: u32 = 14;
const NO_TOGGLE_TO_OFF: u32 = 15;
const COMBO: u32 = 18;
const EDIT: u32 = 19;
const MULTI_SELECT: u32 = 22;
const COMB: u32 = 25;
const RADIOS_IN_UNISON: u32 = 26;

/// Sets the value of each named field, gives each widget of the field an
/// appearance that shows the value, and writes the source and an
/// incremental update to `out`. A field takes its full name, such as
/// `address.city`.
///
/// A text field gets a new normal appearance in the font of its `/DA`, so
/// a viewer shows the value without `/NeedAppearances`. A check box and a
/// radio group get the new `/V` and the `/AS` of each widget. A password
/// field takes a value only with [`FillOptions::flatten`], because its
/// text must not go into the file (ISO 32000-1, Table 228). The page then
/// shows one `*` for each character, and the file has no `/V` of the text.
///
/// # Errors
///
/// [`CosError::Field`] when no field has a name, when the list names a
/// field twice, when a field or the ancestor that it takes `/Ff` from is
/// read-only, or when a field cannot take its value, such as a
/// selection that is not an option, a password with no flatten, `Off` for
/// a radio group that keeps one button on, or an on state that two radio
/// buttons share when they do not turn on in unison.
/// [`CosError::Invalid`] for a flatten of a form with a signature, of a
/// certified document or of a document with usage rights, without
/// [`FillOptions::flatten_signatures`]. The errors of [`list_form_fields`]
/// and of [`IncrementalWriter::write_to`](crate::IncrementalWriter::write_to).
///
/// [`list_form_fields`]: crate::list_form_fields
pub fn fill_form(
    doc: &CosDoc<'_>,
    values: &[(&str, FillValue)],
    options: &FillOptions,
    out: &mut dyn Write,
) -> Result<()> {
    let mut overlay = Overlay::new(doc);
    let tree = FieldTree::read(&overlay)?;
    let mut named = BTreeSet::new();
    let mut drawn = BTreeSet::new();
    for (name, value) in values {
        overlay.limits().check()?;
        let refuse = |reason| CosError::Field {
            name: (*name).to_owned(),
            reason,
        };
        if !named.insert(*name) {
            return Err(refuse("the list names the field twice"));
        }
        let found = tree
            .as_ref()
            .and_then(|tree| Some((tree, tree.find(name)?)));
        let Some((tree, field)) = found else {
            return Err(refuse("the form has no field with this name"));
        };
        if field.flag(READ_ONLY) {
            return Err(refuse("the field is read-only"));
        }
        fill_field(&mut overlay, tree, field, value, options.flatten).map_err(
            |error| match error {
                CosError::Invalid(reason) => refuse(reason),
                error => error,
            },
        )?;
        drawn.insert(field.r);
    }
    if options.flatten
        && let Some(tree) = FieldTree::read(&overlay)?
    {
        flatten::flatten(&mut overlay, &tree, options.flatten_signatures, &drawn)?;
    }
    overlay.write_update(out)
}

fn fill_field(
    overlay: &mut Overlay<'_, '_>,
    tree: &FieldTree,
    field: &TerminalField,
    value: &FillValue,
    flatten: bool,
) -> Result<()> {
    match (field.kind, value) {
        (FieldKind::Text, FillValue::Text(text)) => {
            let max_len = field.inherited.get_int(b"MaxLen");
            if max_len.is_some_and(|max| text.chars().count() as i64 > max) {
                return Err(CosError::Invalid(
                    "the text is longer than the /MaxLen of the field",
                ));
            }
            if field.flag(PASSWORD) {
                if !flatten {
                    return Err(CosError::Invalid(
                        "a password field takes a value only with a flatten",
                    ));
                }
                return draw(overlay, tree, field, std::slice::from_ref(text));
            }
            update(overlay, field.r, |dict| {
                dict.insert("V", Object::String(text_string(text)));
            })?;
            refresh(overlay, tree, field)
        }
        (FieldKind::Checkbox | FieldKind::Radio, FillValue::Checked(false)) => {
            set_state(overlay, field, None)
        }
        (FieldKind::Checkbox | FieldKind::Radio, FillValue::Checked(true)) => {
            let mut states = BTreeSet::new();
            for &widget in &field.widgets {
                let dict = overlay
                    .dict(Some(&Object::Ref(widget)))?
                    .unwrap_or_default();
                states.insert(on_state(overlay, &dict)?.unwrap_or_else(|| "Yes".to_owned()));
            }
            match states.len() {
                1 => set_state(overlay, field, states.pop_first()),
                _ => Err(CosError::Invalid(
                    "the buttons of the field have more than one on state",
                )),
            }
        }
        (FieldKind::Checkbox | FieldKind::Radio, FillValue::Select(state)) if state == "Off" => {
            set_state(overlay, field, None)
        }
        (FieldKind::Checkbox | FieldKind::Radio, FillValue::Select(state)) => {
            set_state(overlay, field, Some(state.clone()))
        }
        (FieldKind::Choice, FillValue::Text(text)) if field.flag(COMBO) && field.flag(EDIT) => {
            update(overlay, field.r, |dict| {
                dict.insert("V", Object::String(text_string(text)));
                dict.remove(b"I");
            })?;
            refresh(overlay, tree, field)
        }
        (FieldKind::Choice, FillValue::Select(choice)) => {
            select(overlay, tree, field, std::slice::from_ref(choice))
        }
        (FieldKind::Choice, FillValue::SelectMany(choices))
            if field.flag(MULTI_SELECT) || choices.len() < 2 =>
        {
            select(overlay, tree, field, choices)
        }
        (FieldKind::Choice, FillValue::SelectMany(_)) => {
            Err(CosError::Invalid("the list box takes one selection"))
        }
        (FieldKind::Button, _) => Err(CosError::Invalid("a push button holds no value")),
        (FieldKind::Signature, _) => Err(CosError::Invalid(
            "fill_form does not sign a signature field",
        )),
        _ => Err(CosError::Invalid(
            "the value does not fit the type of the field",
        )),
    }
}

fn set_state(
    overlay: &mut Overlay<'_, '_>,
    field: &TerminalField,
    state: Option<String>,
) -> Result<()> {
    let radio = field.kind == FieldKind::Radio;
    if radio && state.is_none() && field.flag(NO_TOGGLE_TO_OFF) {
        return Err(CosError::Invalid("the radio group keeps one button on"));
    }
    let mut buttons = Vec::with_capacity(field.widgets.len());
    for &widget in &field.widgets {
        let dict = overlay
            .dict(Some(&Object::Ref(widget)))?
            .unwrap_or_default();
        let own = match on_state(overlay, &dict)? {
            Some(own) => own,
            None => add_check_appearances(overlay, widget, &dict)?,
        };
        let on = state.as_deref() == Some(own.as_str());
        buttons.push((widget, own, on));
    }
    let on = buttons.iter().filter(|(_, _, on)| *on).count();
    if state.is_some() && on == 0 {
        return Err(CosError::Invalid(
            "no button of the field has this on state",
        ));
    }
    if radio && on > 1 && !field.flag(RADIOS_IN_UNISON) {
        return Err(CosError::Invalid(
            "more than one radio button has this on state, and they do not turn on in unison",
        ));
    }
    for (widget, own, on) in buttons {
        let shown = if on { own } else { "Off".to_owned() };
        update(overlay, widget, |dict| {
            dict.insert("AS", Object::Name(Name::from(shown.as_str())));
        })?;
    }
    let value = Name::from(state.as_deref().unwrap_or("Off"));
    update(overlay, field.r, |dict| {
        dict.insert("V", Object::Name(value));
    })
}

fn add_check_appearances(
    overlay: &mut Overlay<'_, '_>,
    widget: ObjRef,
    dict: &Dict,
) -> Result<String> {
    let rect = overlay
        .array(dict.get(b"Rect"))?
        .and_then(|rect| Bounds::from_objects(&rect))
        .unwrap_or(Bounds::new(0.0, 0.0, 0.0, 0.0));
    let (on, off) = check_appearances(rect);
    let on = overlay.add(Node::Stream(on))?;
    let off = overlay.add(Node::Stream(off))?;
    let mut states = Dict::new();
    states.insert("Yes", Object::Ref(on));
    states.insert("Off", Object::Ref(off));
    let mut appearances = Dict::new();
    appearances.insert("N", Object::Dict(states));
    update(overlay, widget, |dict| {
        dict.insert("AP", Object::Dict(appearances));
    })?;
    Ok("Yes".to_owned())
}

fn select(
    overlay: &mut Overlay<'_, '_>,
    tree: &FieldTree,
    field: &TerminalField,
    choices: &[String],
) -> Result<()> {
    let options = choice_options(overlay, field)?;
    let mut indices = Vec::with_capacity(choices.len());
    let mut exports = Vec::with_capacity(choices.len());
    for choice in choices {
        match options
            .iter()
            .position(|option| &option.export == choice || &option.display == choice)
        {
            Some(index) => {
                indices.push(index);
                exports.push(options[index].export.clone());
            }
            None if field.flag(COMBO) && field.flag(EDIT) => exports.push(choice.clone()),
            None => {
                return Err(CosError::Invalid(
                    "the choice is not an option of the field",
                ));
            }
        }
    }
    indices.sort_unstable();
    indices.dedup();
    let value = match exports.as_slice() {
        [] => Object::Null,
        [one] => Object::String(text_string(one)),
        many => Object::Array(
            many.iter()
                .map(|text| Object::String(text_string(text)))
                .collect(),
        ),
    };
    update(overlay, field.r, |dict| {
        match value {
            Object::Null => dict.remove(b"V"),
            value => dict.insert("V", value),
        };
        if indices.is_empty() || field.flag(COMBO) {
            dict.remove(b"I");
        } else {
            let items = indices
                .iter()
                .map(|&index| Object::Int(index as i64))
                .collect();
            dict.insert("I", Object::Array(items));
        }
    })?;
    refresh(overlay, tree, field)
}

pub(crate) fn refresh(
    overlay: &mut Overlay<'_, '_>,
    tree: &FieldTree,
    field: &TerminalField,
) -> Result<()> {
    let own = overlay
        .dict(Some(&Object::Ref(field.r)))?
        .unwrap_or_default();
    let value = overlay
        .object(own.get(b"V"))?
        .or_else(|| field.inherited.get(b"V").cloned());
    let texts: Vec<String> = match &value {
        Some(Object::String(text)) => vec![text::decode(&text.bytes)],
        Some(Object::Array(items)) => items
            .iter()
            .filter_map(Object::as_string)
            .map(|text| text::decode(&text.bytes))
            .collect(),
        _ => Vec::new(),
    };
    draw(overlay, tree, field, &texts)
}

fn draw(
    overlay: &mut Overlay<'_, '_>,
    tree: &FieldTree,
    field: &TerminalField,
    texts: &[String],
) -> Result<()> {
    let shown = match field.kind {
        FieldKind::Text => {
            let mut text = texts.concat();
            if field.flag(PASSWORD) {
                text = "*".repeat(text.chars().count());
            }
            match field.inherited.get_int(b"MaxLen") {
                Some(cells) if field.flag(COMB) && cells > 0 => Shown::Comb {
                    text,
                    cells: usize::try_from(cells).unwrap_or(1),
                },
                _ => Shown::Text {
                    text,
                    multiline: field.flag(MULTILINE),
                },
            }
        }
        FieldKind::Choice if field.flag(COMBO) => {
            let options = choice_options(overlay, field)?;
            let text = texts.first().map_or(String::new(), |text| {
                options
                    .iter()
                    .find(|option| &option.export == text)
                    .map_or(text.clone(), |option| option.display.clone())
            });
            Shown::Text {
                text,
                multiline: false,
            }
        }
        FieldKind::Choice => {
            let options = choice_options(overlay, field)?;
            let selected: Vec<usize> = options
                .iter()
                .enumerate()
                .filter(|(_, option)| texts.contains(&option.export))
                .map(|(index, _)| index)
                .collect();
            let own = overlay
                .dict(Some(&Object::Ref(field.r)))?
                .unwrap_or_default();
            let top = own
                .get_int(b"TI")
                .and_then(|top| usize::try_from(top).ok())
                .unwrap_or(0)
                .min(options.len());
            Shown::List {
                options: options.into_iter().map(|option| option.display).collect(),
                selected,
                top,
            }
        }
        _ => return Ok(()),
    };
    for &widget in &field.widgets {
        overlay.limits().check()?;
        let dict = overlay
            .dict(Some(&Object::Ref(widget)))?
            .unwrap_or_default();
        let stream = text_appearance(overlay, tree, field, &dict, &shown)?;
        let normal = overlay.add(Node::Stream(stream))?;
        let mut appearances = Dict::new();
        appearances.insert("N", Object::Ref(normal));
        update(overlay, widget, |dict| {
            dict.insert("AP", Object::Dict(appearances));
            dict.remove(b"AS");
        })?;
    }
    Ok(())
}

pub(crate) fn update(
    overlay: &mut Overlay<'_, '_>,
    r: ObjRef,
    change: impl FnOnce(&mut Dict),
) -> Result<()> {
    if let Some(mut dict) = overlay.dict(Some(&Object::Ref(r)))? {
        change(&mut dict);
        overlay.set_object(r, Object::Dict(dict));
    }
    Ok(())
}
