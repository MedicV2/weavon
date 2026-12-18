//! Extraction of the fields of a JSON Schema from the text of a document.

mod model;
mod pattern;
mod scan;
mod value;

use std::ops::Range;

use weavon_ast::json::JsonWriter;

use self::model::{Check, Node, Operand, Shape, Source, escape_pointer};
use self::scan::{Cell, Fields, Found, Hit, ROOT, Scan};
use self::value::{Decimal, Value};
use crate::document::{DocumentText, address};
use crate::error::IndexError;
use crate::limits::Interrupt;

/// A JSON Schema whose fields [`Schema::extract`] finds in a document.
///
/// The schema is an object schema in the JSON Schema Draft 2020-12 form,
/// without `$ref`. Each property has one `type` (`object`, `array`,
/// `string`, `number`, `integer` or `boolean`, and `null` is ignored).
/// These keywords change what the extraction finds:
///
/// - `title`, `description` of six words or fewer, and `x-labels` (an
///   array of strings) give labels in addition to the property name, so
///   `invoice_number` with `"title": "Invoice No."` finds `Invoice #:`.
/// - `required` lists the properties that [`Extraction::missing_required`]
///   reports when the document gives no value.
/// - `enum` and `pattern` limit the values. A string field with one of
///   them takes the one distinct value of that kind in the document when
///   no label names the field.
/// - `format: date` reads dates and gives `YYYY-MM-DD`. `format: currency`
///   on a number allows a currency sign or code but no unit word.
/// - `x-sum` and `x-product` (arrays of sibling property names, with
///   `items[].field` for each item of an array and a leading `-` to
///   subtract) and `x-not-before` (a sibling date) are checks. A failed
///   check is a [`Conflict::Check`].
///
/// ```
/// use weavon_index::{DocumentText, FieldValue, Interrupt, Schema};
///
/// let schema = Schema::parse(r#"{"type": "object", "required": ["total"],
///     "properties": {"total": {"type": "number"}, "due": {"type": "string", "format": "date"}}}"#)?;
/// let document = DocumentText::from_plain_text("text", "Invoice", "Total: $1,296.00");
/// let found = schema.extract("invoice.txt", &document, &Interrupt::none())?;
/// assert_eq!(found.get("/total"), Some(&FieldValue::Number("1296".into())));
/// assert_eq!(found.get("/due"), None);
/// assert_eq!(found.evidence[0].locator, "invoice.txt#b1");
/// assert_eq!(found.evidence[0].text, "$1,296.00");
/// # Ok::<(), weavon_index::IndexError>(())
/// ```
pub struct Schema {
    root: Node,
}

/// A value that [`Schema::extract`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldValue {
    /// A boolean.
    Bool(bool),
    /// A number as an exact decimal, as in `-1296.5`, with no exponent and
    /// no zero at the end of the fraction.
    Number(String),
    /// A string. A date is a string in the form `YYYY-MM-DD`.
    String(String),
    /// An array.
    Array(Vec<FieldValue>),
    /// An object, with its properties in the order of the schema.
    Object(Vec<(String, FieldValue)>),
}

/// The place in the document of one value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    /// The JSON Pointer of the field, as in `/line_items/0/amount`.
    pub pointer: String,
    /// The value.
    pub value: FieldValue,
    /// The document path and the block locator, as in `invoice.pdf#p2`.
    pub locator: String,
    /// The byte range of the value in the text of the block.
    pub span: Range<usize>,
    /// The text of the block in that range.
    pub text: String,
}

/// A disagreement that the extraction does not resolve.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Conflict {
    /// The document gives two or more different values for one field, so
    /// the field has no value.
    Values {
        /// The JSON Pointer of the field.
        pointer: String,
        /// The first place of each different value, in document order.
        found: Vec<Evidence>,
    },
    /// The values of the fields fail a check of the schema. The fields
    /// keep the values that the document gives.
    Check {
        /// The JSON Pointer of the field that has the check.
        pointer: String,
        /// The check: `x-sum`, `x-product` or `x-not-before`.
        rule: &'static str,
        /// The value that the check expects, or the earliest date.
        expected: String,
        /// The value of the field.
        found: String,
    },
}

/// The result of [`Schema::extract`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extraction {
    /// The values found, as an object. A field without a value is absent.
    pub data: FieldValue,
    /// The place of each value of `data`, in the order of the schema.
    pub evidence: Vec<Evidence>,
    /// The JSON Pointers of the required fields that have no value and no
    /// conflict. The required fields of an absent object do not count.
    pub missing_required: Vec<String>,
    /// The conflicts, in the order of the schema.
    pub conflicts: Vec<Conflict>,
}

impl Schema {
    /// Reads a JSON Schema.
    ///
    /// # Errors
    ///
    /// [`IndexError::InvalidSchema`] when the schema is not valid JSON or
    /// uses a form that the extraction cannot follow, and
    /// [`IndexError::LimitExceeded`] when it is too large or too deep.
    pub fn parse(json: &str) -> Result<Self, IndexError> {
        Ok(Schema {
            root: model::parse(json)?,
        })
    }

    /// Finds the fields of the schema in the blocks of `document`.
    ///
    /// Each value comes from the text of the document. A value comes from
    /// a `Label: value` line or cell, from a table row of a label and a
    /// value, from a sentence such as `The Effective Date is March 1,
    /// 2024.`, or from a table whose header names the fields of the items
    /// of an array. A heading or a `Label:` line whose label names an
    /// object starts a scope for the fields of that object. The document
    /// decides once if it writes decimals with a comma.
    ///
    /// # Errors
    ///
    /// [`IndexError::Cancelled`] or [`IndexError::Timeout`] from `interrupt`.
    pub fn extract(
        &self,
        path: &str,
        document: &DocumentText,
        interrupt: &Interrupt,
    ) -> Result<Extraction, IndexError> {
        let fields = Fields::new(&self.root);
        let decimal_comma =
            value::writes_decimal_comma(document.blocks.iter().map(|block| block.text.as_str()));
        let scan = scan::scan(&fields, &document.blocks, decimal_comma, interrupt)?;
        let mut resolver = Resolver {
            path,
            document,
            fields: &fields,
            scan,
            evidence: Vec::new(),
            missing: Vec::new(),
            conflicts: Vec::new(),
        };
        let data = resolver
            .object(ROOT, "")
            .unwrap_or(Tree::Object(Vec::new()));
        Ok(Extraction {
            data: data.field_value(),
            evidence: resolver.evidence,
            missing_required: resolver.missing,
            conflicts: resolver.conflicts,
        })
    }
}

impl Extraction {
    /// Returns the value at a JSON Pointer, as in `/line_items/0/amount`.
    pub fn get(&self, pointer: &str) -> Option<&FieldValue> {
        let mut at = &self.data;
        for part in pointer.split('/').skip(1) {
            let part = part.replace("~1", "/").replace("~0", "~");
            at = match at {
                FieldValue::Object(entries) => &entries.iter().find(|(name, _)| *name == part)?.1,
                FieldValue::Array(items) => items.get(part.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        Some(at)
    }

    /// Writes the extraction as one line of JSON with the keys `schema`
    /// (`weavon.fields`), `schema_version`, `data`, `evidence`,
    /// `missing_required` and `conflicts`. The same extraction gives the
    /// same bytes.
    pub fn to_json(&self) -> String {
        let mut out = JsonWriter::new();
        out.object(|out| {
            out.field_str("schema", "weavon.fields")
                .field_str("schema_version", "1.0");
            out.field("data", |out| write_value(out, &self.data));
            out.field("evidence", |out| {
                out.array(|out| {
                    for evidence in &self.evidence {
                        out.item(|out| write_evidence(out, evidence));
                    }
                });
            });
            out.field("missing_required", |out| {
                out.array(|out| {
                    for pointer in &self.missing_required {
                        out.item_str(pointer);
                    }
                });
            });
            out.field("conflicts", |out| {
                out.array(|out| {
                    for conflict in &self.conflicts {
                        out.item(|out| write_conflict(out, conflict));
                    }
                });
            });
        });
        out.into_string()
    }
}

fn write_value(out: &mut JsonWriter, value: &FieldValue) {
    match value {
        FieldValue::Bool(flag) => {
            out.bool(*flag);
        }
        FieldValue::Number(number) => {
            out.raw(number);
        }
        FieldValue::String(text) => {
            out.str(text);
        }
        FieldValue::Array(items) => {
            out.array(|out| {
                for item in items {
                    out.item(|out| write_value(out, item));
                }
            });
        }
        FieldValue::Object(entries) => {
            out.object(|out| {
                for (name, value) in entries {
                    out.field(name, |out| write_value(out, value));
                }
            });
        }
    }
}

fn write_evidence(out: &mut JsonWriter, evidence: &Evidence) {
    out.object(|out| {
        out.field_str("pointer", &evidence.pointer);
        out.field("value", |out| write_value(out, &evidence.value));
        out.field_str("locator", &evidence.locator);
        out.field("span", |out| {
            out.array(|out| {
                out.item(|out| {
                    out.usize(evidence.span.start);
                });
                out.item(|out| {
                    out.usize(evidence.span.end);
                });
            });
        });
        out.field_str("text", &evidence.text);
    });
}

fn write_conflict(out: &mut JsonWriter, conflict: &Conflict) {
    out.object(|out| match conflict {
        Conflict::Values { pointer, found } => {
            out.field_str("kind", "values");
            out.field_str("pointer", pointer);
            out.field("found", |out| {
                out.array(|out| {
                    for evidence in found {
                        out.item(|out| write_evidence(out, evidence));
                    }
                });
            });
        }
        Conflict::Check {
            pointer,
            rule,
            expected,
            found,
        } => {
            out.field_str("kind", "check");
            out.field_str("pointer", pointer);
            out.field_str("rule", rule);
            out.field_str("expected", expected);
            out.field_str("found", found);
        }
    });
}

enum Tree {
    Leaf(Value),
    Array(Vec<Tree>),
    Object(Vec<(String, Tree)>),
}

impl Tree {
    fn field_value(&self) -> FieldValue {
        match self {
            Tree::Leaf(value) => leaf_value(value),
            Tree::Array(items) => FieldValue::Array(items.iter().map(Tree::field_value).collect()),
            Tree::Object(entries) => FieldValue::Object(
                entries
                    .iter()
                    .map(|(name, tree)| (name.clone(), tree.field_value()))
                    .collect(),
            ),
        }
    }

    fn get(&self, name: &str) -> Option<&Tree> {
        match self {
            Tree::Object(entries) => entries
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, tree)| tree),
            _ => None,
        }
    }

    fn number(&self) -> Option<Decimal> {
        match self {
            Tree::Leaf(Value::Number(number)) => Some(*number),
            _ => None,
        }
    }
}

fn leaf_value(value: &Value) -> FieldValue {
    match value {
        Value::Number(number) => FieldValue::Number(number.to_string()),
        Value::Text(text) => FieldValue::String(text.clone()),
        Value::Bool(flag) => FieldValue::Bool(*flag),
    }
}

fn found_value(found: &Found) -> FieldValue {
    match found {
        Found::One(value) => leaf_value(value),
        Found::Many(values) => FieldValue::Array(values.iter().map(leaf_value).collect()),
    }
}

struct Resolver<'a, 's> {
    path: &'a str,
    document: &'a DocumentText,
    fields: &'a Fields<'s>,
    scan: Scan,
    evidence: Vec<Evidence>,
    missing: Vec<String>,
    conflicts: Vec<Conflict>,
}

impl Resolver<'_, '_> {
    fn evidence(
        &self,
        pointer: &str,
        value: FieldValue,
        block: usize,
        span: Range<usize>,
    ) -> Evidence {
        let block = &self.document.blocks[block];
        Evidence {
            pointer: pointer.to_owned(),
            value,
            locator: address(self.path, block.locator.as_str()),
            text: block.text.get(span.clone()).unwrap_or_default().to_owned(),
            span,
        }
    }

    fn object(&mut self, slot: usize, pointer: &str) -> Option<Tree> {
        let mut entries = Vec::new();
        let mut missing = Vec::new();
        for &child in &self.fields.slots[slot].children {
            let node = self.fields.slots[child].node;
            let child_pointer = format!("{pointer}/{}", escape_pointer(&node.name));
            let conflicts = self.conflicts.len();
            let tree = match &node.shape {
                Shape::Object(_) => self.object(child, &child_pointer),
                Shape::Array(item) if matches!(item.shape, Shape::Object(_)) => {
                    self.items(child, &child_pointer)
                }
                _ => self.leaf(child, &child_pointer),
            };
            match tree {
                Some(tree) => entries.push((node.name.clone(), tree)),
                None if node.required && self.conflicts.len() == conflicts => {
                    missing.push(child_pointer)
                }
                None => {}
            }
        }
        if entries.is_empty() && slot != ROOT {
            return None;
        }
        self.missing.append(&mut missing);
        let tree = Tree::Object(entries);
        if let Shape::Object(children) = &self.fields.slots[slot].node.shape {
            self.check(pointer, children, &tree);
        }
        Some(tree)
    }

    fn leaf(&mut self, slot: usize, pointer: &str) -> Option<Tree> {
        let hits = std::mem::take(&mut self.scan.hits[slot]);
        let best = hits.iter().map(|hit| hit.class).max()?;
        let mut distinct: Vec<&Hit> = Vec::new();
        for hit in hits.iter().filter(|hit| hit.class == best) {
            if !distinct.iter().any(|kept| kept.found == hit.found) {
                distinct.push(hit);
            }
        }
        if let [hit] = distinct.as_slice() {
            let evidence = self.evidence(
                pointer,
                found_value(&hit.found),
                hit.block,
                hit.span.clone(),
            );
            self.evidence.push(evidence);
            return Some(match &hit.found {
                Found::One(value) => Tree::Leaf(value.clone()),
                Found::Many(values) => {
                    Tree::Array(values.iter().cloned().map(Tree::Leaf).collect())
                }
            });
        }
        let found = distinct
            .iter()
            .map(|hit| {
                self.evidence(
                    pointer,
                    found_value(&hit.found),
                    hit.block,
                    hit.span.clone(),
                )
            })
            .collect();
        self.conflicts.push(Conflict::Values {
            pointer: pointer.to_owned(),
            found,
        });
        None
    }

    fn items(&mut self, slot: usize, pointer: &str) -> Option<Tree> {
        let rows = std::mem::take(&mut self.scan.rows[slot]);
        if rows.is_empty() {
            return None;
        }
        let Shape::Array(item) = &self.fields.slots[slot].node.shape else {
            return None;
        };
        let Shape::Object(children) = &item.shape else {
            return None;
        };
        let mut items = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            let item_pointer = format!("{pointer}/{index}");
            let mut entries = Vec::new();
            for (child, node) in children.iter().enumerate() {
                let Some(Cell { value, span, .. }) =
                    row.cells.iter().find(|cell| cell.child == child)
                else {
                    continue;
                };
                let child_pointer = format!("{item_pointer}/{}", escape_pointer(&node.name));
                let evidence =
                    self.evidence(&child_pointer, leaf_value(value), row.block, span.clone());
                self.evidence.push(evidence);
                entries.push((node.name.clone(), Tree::Leaf(value.clone())));
            }
            let tree = Tree::Object(entries);
            self.check(&item_pointer, children, &tree);
            items.push(tree);
        }
        Some(Tree::Array(items))
    }

    fn check(&mut self, pointer: &str, children: &[Node], object: &Tree) {
        for node in children {
            let Some(own) = object.get(&node.name) else {
                continue;
            };
            let child_pointer = format!("{pointer}/{}", escape_pointer(&node.name));
            for check in &node.checks {
                let failure = match (check, own) {
                    (Check::Sum(operands), Tree::Leaf(Value::Number(found))) => {
                        combine(object, operands, Decimal::zero(), Decimal::checked_add)
                            .filter(|total| total != found)
                            .map(|total| (total.to_string(), found.to_string()))
                    }
                    (Check::Product(operands), Tree::Leaf(Value::Number(found))) => {
                        combine(object, operands, Decimal::one(), Decimal::checked_mul)
                            .filter(|product| !product.rounds_to(*found))
                            .map(|product| (product.to_string(), found.to_string()))
                    }
                    (Check::NotBefore(other), Tree::Leaf(Value::Text(date))) => {
                        match object.get(other) {
                            Some(Tree::Leaf(Value::Text(earliest))) if date < earliest => {
                                Some((earliest.clone(), date.clone()))
                            }
                            _ => None,
                        }
                    }
                    _ => None,
                };
                if let Some((expected, found)) = failure {
                    self.conflicts.push(Conflict::Check {
                        pointer: child_pointer.clone(),
                        rule: check.rule(),
                        expected,
                        found,
                    });
                }
            }
        }
    }
}

fn combine(
    object: &Tree,
    operands: &[Operand],
    start: Decimal,
    step: fn(Decimal, Decimal) -> Option<Decimal>,
) -> Option<Decimal> {
    let mut result = start;
    for operand in operands {
        for term in terms(object, &operand.source) {
            let term = term?;
            result = step(
                result,
                if operand.negative {
                    term.negated()
                } else {
                    term
                },
            )?;
        }
    }
    Some(result)
}

fn terms(object: &Tree, source: &Source) -> Vec<Option<Decimal>> {
    match source {
        Source::Field(name) => vec![object.get(name).and_then(Tree::number)],
        Source::Items { array, field } => match object.get(array) {
            Some(Tree::Array(items)) if !items.is_empty() => items
                .iter()
                .map(|item| item.get(field).and_then(Tree::number))
                .collect(),
            _ => vec![None],
        },
    }
}
