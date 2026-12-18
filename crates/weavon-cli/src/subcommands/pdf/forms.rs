use std::path::Path;

use weavon::ast::json::{JsonKind, JsonWriter, parse_value};
use weavon::{DiagnosticFormat, Error, Result, byte_source::SliceSource};
use weavon_cos::{CosDoc, FieldKind, FieldValue, FillValue, FormField, list_form_fields};

use super::MAX_BYTES;
use super::edit::{failed, invalid, limits, read, unopened};
use super::flags::{Flags, usage};

const MAX_DATA: usize = 16 << 20;

pub(super) struct Setting {
    pub(super) name: String,
    pub(super) value: UntypedValue,
}

pub(super) enum UntypedValue {
    Text(String),
    Bool(bool),
    List(Vec<String>),
}

pub(super) fn list(args: &[String]) -> Result<i32> {
    let flags = Flags::parse(args, &["--format"])?;
    let [file] = flags.files[..] else {
        return Err(usage());
    };
    let json = match flags.one("--format").map(DiagnosticFormat::parse) {
        None | Some(Some(DiagnosticFormat::Human)) => false,
        Some(Some(DiagnosticFormat::Json)) => true,
        Some(_) => return Err(usage()),
    };
    let source = SliceSource(read(Path::new(file), MAX_BYTES)?);
    let doc = CosDoc::open(&source, limits(false)).map_err(|e| unopened(file, e))?;
    let fields = list_form_fields(&doc).map_err(failed)?;
    let text = if json {
        fields_json(&fields)
    } else {
        fields_text(&fields)
    };
    crate::write_stdout(text.as_bytes())?;
    Ok(0)
}

fn kind_name(kind: FieldKind) -> &'static str {
    match kind {
        FieldKind::Text => "text",
        FieldKind::Checkbox => "checkbox",
        FieldKind::Radio => "radio",
        FieldKind::Button => "button",
        FieldKind::Choice => "choice",
        FieldKind::Signature => "signature",
        _ => "other",
    }
}

fn fields_text(fields: &[FormField]) -> String {
    if fields.is_empty() {
        return "The file has no form fields.\n".into();
    }
    let blocks: Vec<String> = fields
        .iter()
        .map(|field| {
            let mut block = weavon::ast::join_text!(
                "Field: ",
                field.name,
                "\nType: ",
                kind_name(field.kind),
                "\n"
            );
            let value = match &field.value {
                Some(FieldValue::Text(text) | FieldValue::State(text)) => Some(text.clone()),
                Some(FieldValue::Choices(list)) => Some(list.join(", ")),
                Some(FieldValue::Signed) => Some("signed".into()),
                _ => None,
            };
            if let Some(value) = value {
                block.push_str(&weavon::ast::join_text!("Value: ", value, "\n"));
            }
            if !field.options.is_empty() {
                let options: Vec<String> = field
                    .options
                    .iter()
                    .map(|option| match &option.label {
                        Some(label) => format!("{} ({label})", option.value),
                        None => option.value.clone(),
                    })
                    .collect();
                block.push_str(&weavon::ast::join_text!(
                    "Options: ",
                    options.join(", "),
                    "\n"
                ));
            }
            let flags: Vec<&str> = [(field.read_only, "read-only"), (field.required, "required")]
                .into_iter()
                .filter_map(|(on, name)| on.then_some(name))
                .collect();
            if !flags.is_empty() {
                block.push_str(&weavon::ast::join_text!("Flags: ", flags.join(", "), "\n"));
            }
            block
        })
        .collect();
    blocks.join("\n")
}

fn fields_json(fields: &[FormField]) -> String {
    let mut out = JsonWriter::pretty(2);
    out.object(|out| {
        out.field("fields", |out| {
            out.array(|out| {
                for field in fields {
                    out.item(|out| {
                        field_json(out, field);
                    });
                }
            });
        });
    });
    let mut text = out.into_string();
    text.push('\n');
    text
}

fn field_json(out: &mut JsonWriter, field: &FormField) {
    out.object(|out| {
        out.field_str("name", &field.name);
        out.field_str("type", kind_name(field.kind));
        out.field("value", |out| {
            match &field.value {
                Some(FieldValue::Text(text) | FieldValue::State(text)) => out.str(text),
                Some(FieldValue::Choices(list)) => out.array(|out| {
                    for item in list {
                        out.item_str(item);
                    }
                }),
                _ => out.null(),
            };
        });
        out.field("options", |out| {
            out.array(|out| {
                for option in &field.options {
                    out.item(|out| {
                        out.object(|out| {
                            out.field_str("value", &option.value);
                            out.field_opt_str("label", option.label.as_deref());
                        });
                    });
                }
            });
        });
        out.field_bool("readOnly", field.read_only);
        out.field_bool("required", field.required);
        if field.kind == FieldKind::Signature {
            out.field_bool("signed", field.value == Some(FieldValue::Signed));
        }
        out.field("widgets", |out| {
            out.array(|out| {
                for widget in &field.widgets {
                    out.item(|out| {
                        out.object(|out| {
                            match widget.page {
                                Some(page) => out.field_usize("page", page),
                                None => out.field_null("page"),
                            };
                            match widget.rect {
                                Some(rect) => out.field("rect", |out| {
                                    out.array(|out| {
                                        for coord in rect.coords() {
                                            out.item(|out| {
                                                out.f64(coord);
                                            });
                                        }
                                    });
                                }),
                                None => out.field_null("rect"),
                            };
                        });
                    });
                }
            });
        });
    });
}

pub(super) fn settings(flags: &Flags<'_>) -> Result<Vec<Setting>> {
    let mut settings = match flags.one("--data") {
        Some(file) => data(file)?,
        None => Vec::new(),
    };
    for pair in flags.all("--set") {
        let (name, value) = pair.split_once('=').ok_or_else(usage)?;
        if name.is_empty() {
            return Err(usage());
        }
        settings.push(Setting {
            name: name.into(),
            value: UntypedValue::Text(value.into()),
        });
    }
    if settings.is_empty() && !flags.on("--flatten") {
        return Err(usage());
    }
    Ok(settings)
}

fn data(file: &str) -> Result<Vec<Setting>> {
    let bytes = read(Path::new(file), MAX_DATA)?;
    let refuse = |reason: &str| Error::Option(weavon::ast::join_text!(file, " ", reason).into());
    let text = std::str::from_utf8(&bytes).map_err(|_| refuse("is not UTF-8 text."))?;
    let tape = parse_value(text, 4)
        .map_err(|e| refuse(&weavon::ast::join_text!("is not valid JSON. ", e)))?;
    let root = tape.root();
    if !matches!(root.kind(), JsonKind::Object) {
        return Err(refuse(
            "does not hold a JSON object of field names and values.",
        ));
    }
    let mut settings = Vec::new();
    for (name, value) in root.entries() {
        let value = match value.kind() {
            JsonKind::String(text) | JsonKind::Number(text) => UntypedValue::Text(text.into()),
            JsonKind::Bool(on) => UntypedValue::Bool(on),
            JsonKind::Array => value
                .items()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Option<_>>()
                .map(UntypedValue::List)
                .ok_or_else(|| {
                    refuse(&weavon::ast::join_text!(
                        "gives field ",
                        name,
                        " a list that is not text."
                    ))
                })?,
            _ => {
                return Err(refuse(&weavon::ast::join_text!(
                    "gives field ",
                    name,
                    " a value that is not text, a number, true, false or a list."
                )));
            }
        };
        settings.push(Setting {
            name: name.into(),
            value,
        });
    }
    Ok(settings)
}

pub(super) fn resolve<'s>(
    doc: &CosDoc<'_>,
    settings: &'s [Setting],
) -> Result<Vec<(&'s str, FillValue)>> {
    let fields = list_form_fields(doc).map_err(failed)?;
    settings
        .iter()
        .map(|setting| {
            let name = &setting.name;
            let field = fields
                .iter()
                .find(|field| field.name == *name)
                .ok_or_else(|| {
                    failed(weavon::ast::join_text!("The form has no field ", name, "."))
                })?;
            let value = match (field.kind, &setting.value) {
                (FieldKind::Text, UntypedValue::Text(text)) => FillValue::Text(text.clone()),
                (FieldKind::Checkbox | FieldKind::Radio, UntypedValue::Bool(on)) => {
                    FillValue::Checked(*on)
                }
                (
                    FieldKind::Checkbox | FieldKind::Radio | FieldKind::Choice,
                    UntypedValue::Text(text),
                ) => FillValue::Select(text.clone()),
                (FieldKind::Choice, UntypedValue::List(list)) => {
                    FillValue::SelectMany(list.clone())
                }
                (
                    FieldKind::Text | FieldKind::Checkbox | FieldKind::Radio | FieldKind::Choice,
                    _,
                ) => {
                    return Err(failed(format!(
                        "Field {name} is a {} field and cannot take this value.",
                        kind_name(field.kind)
                    )));
                }
                (_, UntypedValue::Text(text)) => FillValue::Text(text.clone()),
                (_, _) => {
                    return Err(failed(format!(
                        "Field {name} is a {} field and takes no value.",
                        kind_name(field.kind)
                    )));
                }
            };
            Ok((name.as_str(), value))
        })
        .collect()
}

pub(super) fn confirm(
    source: &CosDoc<'_>,
    output: &CosDoc<'_>,
    settings: &[Setting],
    flatten: bool,
) -> Result<()> {
    let wanted = resolve(source, settings)?;
    let fields = list_form_fields(output).map_err(failed)?;
    for (name, value) in &wanted {
        let field = fields.iter().find(|field| field.name == *name);
        let kept = match field {
            None => flatten,
            Some(field) => !flatten && holds(field, value),
        };
        if !kept {
            return Err(invalid());
        }
    }
    Ok(())
}

fn holds(field: &FormField, value: &FillValue) -> bool {
    let chosen = |found: &str, given: &str| {
        found == given
            || field
                .options
                .iter()
                .any(|option| option.value == found && option.label.as_deref() == Some(given))
    };
    match (value, &field.value) {
        (FillValue::Text(text), Some(FieldValue::Text(found))) => found == text,
        (FillValue::Checked(on), Some(FieldValue::State(state))) => (state != "Off") == *on,
        (FillValue::Select(given), Some(FieldValue::State(state))) => state == given,
        (FillValue::Select(given), Some(FieldValue::Text(found))) => chosen(found, given),
        (FillValue::SelectMany(list), Some(FieldValue::Choices(found))) => {
            list.len() == found.len() && list.iter().zip(found).all(|(g, f)| chosen(f, g))
        }
        (FillValue::SelectMany(list), Some(FieldValue::Text(found))) => {
            matches!(&list[..], [given] if chosen(found, given))
        }
        (FillValue::SelectMany(list), None) => list.is_empty(),
        _ => false,
    }
}
