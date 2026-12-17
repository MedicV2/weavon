use weavon_ast::json::{JsonKind, JsonTape, JsonValue};

use super::pattern::Pattern;
use crate::error::IndexError;
use crate::fold::fold;
use crate::limits::check_limit;

const MAX_SCHEMA_BYTES: usize = 1 << 20;
const MAX_SCHEMA_VALUES: usize = 1 << 16;
const MAX_FIELDS: usize = 4096;
const MAX_DEPTH: usize = 16;
const MAX_DESCRIPTION_WORDS: usize = 6;
const SYNONYMS: [(&str, &str); 6] = [
    ("amt", "amount"),
    ("nbr", "number"),
    ("no", "number"),
    ("num", "number"),
    ("pct", "percent"),
    ("qty", "quantity"),
];

pub(super) struct Node {
    pub(super) name: String,
    pub(super) labels: Vec<Vec<String>>,
    pub(super) required: bool,
    pub(super) shape: Shape,
    pub(super) checks: Vec<Check>,
}

pub(super) enum Shape {
    Object(Vec<Node>),
    Array(Box<Node>),
    Scalar(Scalar),
}

pub(super) struct Scalar {
    pub(super) kind: Kind,
    pub(super) choices: Vec<String>,
    pub(super) pattern: Option<Pattern>,
    pub(super) money: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    String,
    Number,
    Integer,
    Boolean,
    Date,
}

impl Kind {
    pub(super) fn numeric(self) -> bool {
        matches!(self, Kind::Number | Kind::Integer)
    }
}

pub(super) enum Check {
    Sum(Vec<Operand>),
    Product(Vec<Operand>),
    NotBefore(String),
}

impl Check {
    pub(super) fn rule(&self) -> &'static str {
        match self {
            Check::Sum(_) => "x-sum",
            Check::Product(_) => "x-product",
            Check::NotBefore(_) => "x-not-before",
        }
    }
}

pub(super) struct Operand {
    pub(super) negative: bool,
    pub(super) source: Source,
}

pub(super) enum Source {
    Field(String),
    Items { array: String, field: String },
}

impl Node {
    pub(super) fn child(&self, name: &str) -> Option<&Node> {
        match &self.shape {
            Shape::Object(children) => children.iter().find(|child| child.name == name),
            _ => None,
        }
    }

    pub(super) fn scalar_kind(&self) -> Option<Kind> {
        match &self.shape {
            Shape::Scalar(scalar) => Some(scalar.kind),
            _ => None,
        }
    }
}

fn invalid(pointer: &str, reason: impl Into<String>) -> IndexError {
    IndexError::InvalidSchema {
        pointer: pointer.to_owned(),
        reason: reason.into(),
    }
}

pub(super) fn parse(text: &str) -> Result<Node, IndexError> {
    check_limit(
        "max_schema_bytes",
        text.len() as u64,
        MAX_SCHEMA_BYTES as u64,
    )?;
    let tape = JsonTape::parse_with_max_values(text.as_bytes(), MAX_SCHEMA_VALUES)
        .map_err(|error| invalid("", error.to_string()))?;
    let mut fields = 0;
    let root = node(tape.root(), "", "", 0, &mut fields)?;
    if !matches!(root.shape, Shape::Object(_)) {
        return Err(invalid("", "the root schema is not of type object"));
    }
    Ok(root)
}

fn node(
    value: JsonValue<'_>,
    pointer: &str,
    name: &str,
    depth: usize,
    fields: &mut usize,
) -> Result<Node, IndexError> {
    if !matches!(value.kind(), JsonKind::Object) {
        return Err(invalid(pointer, "a schema is not a JSON object"));
    }
    *fields += 1;
    check_limit("max_schema_fields", *fields as u64, MAX_FIELDS as u64)?;
    check_limit("max_schema_depth", depth as u64, MAX_DEPTH as u64)?;
    if value.lookup("$ref").is_some() {
        return Err(invalid(pointer, "$ref is not supported"));
    }
    let text = |key: &str| value.lookup(key).and_then(|v| v.as_str());
    let shape = match schema_type(value, pointer)? {
        "object" => Shape::Object(properties(value, pointer, depth, fields)?),
        "array" => {
            let items_pointer = format!("{pointer}/items");
            let items = value
                .lookup("items")
                .ok_or_else(|| invalid(pointer, "an array has no items schema"))?;
            Shape::Array(Box::new(node(
                items,
                &items_pointer,
                name,
                depth + 1,
                fields,
            )?))
        }
        kind => Shape::Scalar(scalar(value, pointer, kind)?),
    };
    let mut written = vec![humanize(name)];
    written.extend(text("title").map(str::to_owned));
    written.extend(
        text("description")
            .filter(|text| text.split_whitespace().count() <= MAX_DESCRIPTION_WORDS)
            .map(str::to_owned),
    );
    if let Some(extra) = value.lookup("x-labels") {
        for item in extra.items() {
            let label = item
                .as_str()
                .ok_or_else(|| invalid(pointer, "a label of x-labels is not a string"))?;
            written.push(label.to_owned());
        }
    }
    let mut labels = Vec::new();
    for label in written {
        let words = label_words(&label);
        if !words.is_empty() && !labels.contains(&words) {
            labels.push(words);
        }
    }
    Ok(Node {
        name: name.to_owned(),
        labels,
        required: false,
        shape,
        checks: checks(value, pointer)?,
    })
}

fn schema_type<'a>(value: JsonValue<'a>, pointer: &str) -> Result<&'a str, IndexError> {
    let names: Vec<&str> = match value.lookup("type") {
        Some(found) => match found.kind() {
            JsonKind::String(name) => vec![name],
            JsonKind::Array => found
                .items()
                .map(|item| {
                    item.as_str()
                        .ok_or_else(|| invalid(pointer, "a type is not a string"))
                })
                .collect::<Result<_, _>>()?,
            _ => return Err(invalid(pointer, "type is not a string or an array")),
        },
        None if value.lookup("properties").is_some() => vec!["object"],
        None if value.lookup("items").is_some() => vec!["array"],
        None if value.lookup("enum").is_some() => vec!["string"],
        None => return Err(invalid(pointer, "the schema has no type")),
    };
    let mut types = names.into_iter().filter(|name| *name != "null");
    match (types.next(), types.next()) {
        (Some(name), None)
            if matches!(
                name,
                "object" | "array" | "string" | "number" | "integer" | "boolean"
            ) =>
        {
            Ok(name)
        }
        (Some(_), None) => Err(invalid(pointer, "the type is not known")),
        _ => Err(invalid(pointer, "the schema has more than one type")),
    }
}

fn properties(
    value: JsonValue<'_>,
    pointer: &str,
    depth: usize,
    fields: &mut usize,
) -> Result<Vec<Node>, IndexError> {
    let mut children = Vec::new();
    if let Some(properties) = value.lookup("properties") {
        if !matches!(properties.kind(), JsonKind::Object) {
            return Err(invalid(pointer, "properties is not an object"));
        }
        for (name, child) in properties.entries() {
            let child_pointer = format!("{pointer}/properties/{}", escape_pointer(name));
            children.push(node(child, &child_pointer, name, depth + 1, fields)?);
        }
    }
    if let Some(required) = value.lookup("required") {
        for item in required.items() {
            let name = item
                .as_str()
                .ok_or_else(|| invalid(pointer, "a required name is not a string"))?;
            let child = children
                .iter_mut()
                .find(|child| child.name == name)
                .ok_or_else(|| {
                    invalid(
                        pointer,
                        format!("required names {name:?}, which is not a property"),
                    )
                })?;
            child.required = true;
        }
    }
    for (index, child) in children.iter().enumerate() {
        let child_pointer = format!("{pointer}/properties/{}", escape_pointer(&child.name));
        for check in &child.checks {
            check_operands(&children, index, check, &child_pointer)?;
        }
    }
    Ok(children)
}

fn scalar(value: JsonValue<'_>, pointer: &str, kind: &str) -> Result<Scalar, IndexError> {
    let format = value.lookup("format").and_then(|format| format.as_str());
    let kind = match (kind, format) {
        ("string", Some("date")) => Kind::Date,
        ("string", _) => Kind::String,
        ("number", _) => Kind::Number,
        ("integer", _) => Kind::Integer,
        _ => Kind::Boolean,
    };
    let pattern = match value.lookup("pattern") {
        Some(found) if kind == Kind::String => {
            let source = found
                .as_str()
                .ok_or_else(|| invalid(pointer, "pattern is not a string"))?;
            Some(Pattern::parse(source).map_err(|reason| invalid(pointer, reason))?)
        }
        _ => None,
    };
    let mut choices = Vec::new();
    if let Some(found) = value.lookup("enum") {
        for item in found.items() {
            choices.push(match item.kind() {
                JsonKind::String(text) => text.to_owned(),
                JsonKind::Number(text) => text.to_owned(),
                JsonKind::Bool(flag) => flag.to_string(),
                _ => {
                    return Err(invalid(
                        pointer,
                        "an enum value is not a string, number or boolean",
                    ));
                }
            });
        }
    }
    Ok(Scalar {
        kind,
        choices,
        pattern,
        money: kind.numeric() && format == Some("currency"),
    })
}

fn checks(value: JsonValue<'_>, pointer: &str) -> Result<Vec<Check>, IndexError> {
    let operands = |key: &str| -> Result<Option<Vec<Operand>>, IndexError> {
        let Some(found) = value.lookup(key) else {
            return Ok(None);
        };
        let mut operands = Vec::new();
        for item in found.items() {
            let text = item
                .as_str()
                .ok_or_else(|| invalid(pointer, format!("an operand of {key} is not a string")))?;
            let (negative, text) = match text.strip_prefix('-') {
                Some(rest) => (true, rest),
                None => (false, text),
            };
            let source = match text.split_once("[].") {
                Some((array, field)) => Source::Items {
                    array: array.to_owned(),
                    field: field.to_owned(),
                },
                None => Source::Field(text.to_owned()),
            };
            operands.push(Operand { negative, source });
        }
        if operands.is_empty() {
            return Err(invalid(pointer, format!("{key} has no operands")));
        }
        Ok(Some(operands))
    };
    let mut checks = Vec::new();
    if let Some(operands) = operands("x-sum")? {
        checks.push(Check::Sum(operands));
    }
    if let Some(operands) = operands("x-product")? {
        checks.push(Check::Product(operands));
    }
    if let Some(found) = value.lookup("x-not-before") {
        let name = found
            .as_str()
            .ok_or_else(|| invalid(pointer, "x-not-before is not a string"))?;
        checks.push(Check::NotBefore(name.to_owned()));
    }
    Ok(checks)
}

fn check_operands(
    siblings: &[Node],
    index: usize,
    check: &Check,
    pointer: &str,
) -> Result<(), IndexError> {
    let sibling = |name: &str| siblings.iter().find(|node| node.name == name);
    let want_numeric = |kind: Option<Kind>| kind.is_some_and(Kind::numeric);
    let own = siblings[index].scalar_kind();
    let fails = |what: String| Err(invalid(pointer, what));
    match check {
        Check::Sum(operands) | Check::Product(operands) => {
            if !want_numeric(own) {
                return fails(format!(
                    "{} is on a field that is not a number",
                    check.rule()
                ));
            }
            for operand in operands {
                let kind = match &operand.source {
                    Source::Field(name) => sibling(name).and_then(Node::scalar_kind),
                    Source::Items { array, field } => {
                        match sibling(array).map(|node| &node.shape) {
                            Some(Shape::Array(items)) => {
                                items.child(field).and_then(Node::scalar_kind)
                            }
                            _ => None,
                        }
                    }
                };
                if !want_numeric(kind) {
                    return fails(format!(
                        "an operand of {} is not a number field",
                        check.rule()
                    ));
                }
            }
        }
        Check::NotBefore(name) => {
            if own != Some(Kind::Date)
                || sibling(name).and_then(Node::scalar_kind) != Some(Kind::Date)
            {
                return fails("x-not-before needs two date fields".to_owned());
            }
        }
    }
    Ok(())
}

pub(super) fn escape_pointer(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

fn humanize(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut previous: Option<char> = None;
    for c in name.chars() {
        if c.is_uppercase() && previous.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit()) {
            out.push(' ');
        }
        out.push(if c == '_' || c == '-' { ' ' } else { c });
        previous = Some(c);
    }
    out
}

pub(super) fn label_words(text: &str) -> Vec<String> {
    let mut plain = String::with_capacity(text.len());
    let mut depth = 0usize;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            '#' => plain.push_str(" number "),
            '-' if plain.ends_with(char::is_alphanumeric)
                && chars.peek().is_some_and(|next| next.is_alphanumeric()) => {}
            _ => plain.push(c),
        }
    }
    fold(&plain)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .skip_while(|word| word.bytes().all(|b| b.is_ascii_digit()))
        .map(canonical_word)
        .collect()
}

pub(super) fn canonical_word(word: &str) -> String {
    match SYNONYMS.binary_search_by(|(short, _)| (*short).cmp(word)) {
        Ok(found) => SYNONYMS[found].1.to_owned(),
        Err(_) => word.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_come_from_names_titles_and_short_descriptions() {
        assert_eq!(label_words("Invoice No. (original)"), ["invoice", "number"]);
        assert_eq!(label_words("Qty #"), ["quantity", "number"]);
        assert_eq!(label_words("4.2 Sub-total"), ["subtotal"]);
        assert_eq!(humanize("invoiceNumber"), "invoice Number");
        assert_eq!(humanize("unit_price-2"), "unit price 2");
        let root = parse(
            r#"{"type": "object", "properties": {"total": {"type": "number",
                "title": "Grand Total", "description": "Total amount due"}}}"#,
        )
        .unwrap();
        let Shape::Object(children) = &root.shape else {
            panic!("an object");
        };
        assert_eq!(
            children[0].labels,
            [
                vec!["total"],
                vec!["grand", "total"],
                vec!["total", "amount", "due"]
            ]
        );
    }

    #[test]
    fn schemas_that_cannot_be_used_are_errors() {
        for schema in [
            "[]",
            r#"{"type": "string"}"#,
            r#"{"type": "object", "properties": {"a": {"type": ["string", "number"]}}}"#,
            r#"{"type": "object", "properties": {"a": {"type": "string"}}, "required": ["b"]}"#,
            r##"{"type": "object", "properties": {"a": {"$ref": "#/$defs/a"}}}"##,
            r#"{"type": "object", "properties": {"a": {"type": "string", "pattern": "(?=x)"}}}"#,
            r#"{"type": "object", "properties": {"a": {"type": "array"}}}"#,
            r#"{"type": "object", "properties": {"a": {"type": "number", "x-sum": ["b"]}, "b": {"type": "string"}}}"#,
            r#"{"type": "object", "properties": {"a": {"type": "string", "format": "date", "x-not-before": "b"}}}"#,
            "{",
        ] {
            assert!(
                matches!(parse(schema), Err(IndexError::InvalidSchema { .. })),
                "{schema}"
            );
        }
        let deep = format!(
            "{}{{\"type\": \"string\"}}{}",
            r#"{"type": "object", "properties": {"a": "#.repeat(20),
            "}}".repeat(20)
        );
        assert!(matches!(
            parse(&deep),
            Err(IndexError::LimitExceeded { .. })
        ));
    }
}
