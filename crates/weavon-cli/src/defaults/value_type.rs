//! The value types of the defaults keys and the decoder of a value by its type.

use super::*;
use weavon::shared::IntoText;

/// An enumerated string value of a defaults key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnumKind {
    /// `wrap`: `auto | none | preserve`.
    Wrap,
    /// `top-level-division`: `section | chapter | part | default`.
    Division,
    /// `track-changes`: `accept | reject | all`.
    Changes,
    /// `reference-location`: `block | section | document`.
    Location,
    /// `figure-caption-position` / `table-caption-position`: `above | below`.
    Caption,
    /// `email-obfuscation`: `none | references | javascript`.
    Obfuscation,
    /// `cite-method`: `citeproc | natbib | biblatex`.
    Cite,
}

impl EnumKind {
    fn error_prefix(self) -> &'static str {
        match self {
            EnumKind::Wrap => "Unknown wrap method",
            EnumKind::Division => "Unknown top level division",
            EnumKind::Changes => "Unknown track changes method",
            EnumKind::Location => "Unknown reference location",
            EnumKind::Caption => "Unknown caption position",
            EnumKind::Obfuscation => "Unknown obfuscation method",
            EnumKind::Cite => "Unknown citation method:",
        }
    }

    fn accepts(self, name: &str) -> bool {
        match self {
            EnumKind::Wrap => weavon::ast::is_name!(name, "auto" | "none" | "preserve"),
            EnumKind::Division => {
                weavon::ast::is_name!(name, "section" | "chapter" | "part" | "default")
            }
            EnumKind::Changes => weavon::ast::is_name!(name, "accept" | "reject" | "all"),
            EnumKind::Location => weavon::ast::is_name!(name, "block" | "section" | "document"),
            EnumKind::Caption => matches!(name, "above" | "below"),
            EnumKind::Obfuscation => {
                weavon::ast::is_name!(name, "none" | "references" | "javascript")
            }
            EnumKind::Cite => weavon::ast::is_name!(name, "citeproc" | "natbib" | "biblatex"),
        }
    }
}

/// A Haskell constructor string value of a defaults key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConstructorKind {
    /// `eol`: `crlf | lf | native`.
    LineEnding,
    /// `ipynb-output`: `IpynbOutputAll | IpynbOutputNone | IpynbOutputBest`.
    IpynbOutput,
}

impl ConstructorKind {
    fn type_name(self) -> &'static str {
        match self {
            ConstructorKind::LineEnding => "LineEnding",
            ConstructorKind::IpynbOutput => "IpynbOutput",
        }
    }

    fn accepts(self, name: &str) -> bool {
        match self {
            ConstructorKind::LineEnding => weavon::ast::is_name!(name, "crlf" | "lf" | "native"),
            ConstructorKind::IpynbOutput => {
                weavon::ast::is_name!(
                    name,
                    "IpynbOutputAll" | "IpynbOutputNone" | "IpynbOutputBest"
                )
            }
        }
    }
}

/// The type of the value of a defaults key, as Pandoc decodes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    /// A string.
    Text,
    /// A string, or null for "not set".
    OptText,
    /// A string or a list of strings.
    TextOrList,
    /// A string, a list of strings, or null for "not set".
    OptTextOrList,
    /// A list of strings.
    TextList,
    /// A list of strings, or null for "not set".
    OptTextList,
    /// `true` or `false`.
    Bool,
    /// An integer.
    Int,
    /// An integer, or null for "not set".
    OptInt,
    /// A list of integers.
    IntList,
    /// One of the names of [`EnumKind`].
    Enum(EnumKind),
    /// One of the constructor names of [`ConstructorKind`].
    Constructor(ConstructorKind),
    /// A value that the setter decodes itself.
    Special,
}

/// A decoded value. The setter gets the variant that the type gives.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Decoded {
    Text(String),
    OptText(Option<String>),
    Texts(Vec<String>),
    OptTexts(Option<Vec<String>>),
    Bool(bool),
    Int(i64),
    OptInt(Option<i64>),
    Ints(Vec<i64>),
    Name(String),
    Special,
}

/// Returns the type of a key, or `None` for a key that Pandoc does not know.
///
/// The types come from the oracle matrix in `conformance/cases/cli/defaults-types.toml`.
pub fn value_type(key: &str) -> Option<ValueType> {
    // Packed as `key\0<tag>\0` where `<tag>` is a single ASCII byte.
    let mut it = weavon_data::cold::get(weavon_data::cold::CLI_DEFAULTS_TYPES).split('\0');
    let tag = loop {
        let (Some(k), Some(t)) = (it.next(), it.next()) else {
            return None;
        };
        if k == key {
            break t.as_bytes().copy_at(0);
        }
    };
    Some(match tag {
        b'a' => ValueType::OptText,
        b'b' => ValueType::OptTextOrList,
        b'c' => ValueType::OptTextList,
        b'd' => ValueType::Text,
        b'e' => ValueType::TextOrList,
        b'f' => ValueType::Special,
        b'g' => ValueType::TextList,
        b'h' => ValueType::Bool,
        b'i' => ValueType::Int,
        b'j' => ValueType::OptInt,
        b'k' => ValueType::IntList,
        b'l' => ValueType::Enum(EnumKind::Wrap),
        b'm' => ValueType::Enum(EnumKind::Division),
        b'n' => ValueType::Constructor(ConstructorKind::LineEnding),
        b'o' => ValueType::Enum(EnumKind::Changes),
        b'p' => ValueType::Enum(EnumKind::Location),
        b'q' => ValueType::Enum(EnumKind::Caption),
        b'r' => ValueType::Enum(EnumKind::Obfuscation),
        b's' => ValueType::Constructor(ConstructorKind::IpynbOutput),
        _ => ValueType::Enum(EnumKind::Cite),
    })
}

fn text_list(node: &Node) -> std::result::Result<Vec<String>, KeyError> {
    let items = list(node)?;
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        out.push(text(item).map_err(|e| at(index, e))?);
    }
    Ok(out)
}

/// Decodes a value by its type, as Aeson does for the field of Pandoc.
pub(super) fn decode(node: &Node, kind: ValueType) -> std::result::Result<Decoded, KeyError> {
    let null = node.is_null();
    Ok(match kind {
        ValueType::Text => Decoded::Text(text(node)?),
        ValueType::OptText if null => Decoded::OptText(None),
        ValueType::OptText => Decoded::OptText(Some(text(node)?)),
        ValueType::TextOrList | ValueType::OptTextOrList => {
            if null && kind == ValueType::OptTextOrList {
                Decoded::OptTexts(None)
            } else if let Kind::Sequence(items) = &node.kind {
                // Pandoc tries a string first, so a list with an item that is
                // not a string gives the error of the string attempt.
                if !items.iter().all(NodeExt::is_string) {
                    return Err((
                        "parsing Text failed, expected String, but encountered Array".to_owned(),
                        node.mark(),
                    ));
                }
                Decoded::OptTexts(Some(text_list(node)?))
            } else {
                Decoded::OptTexts(Some(vec![text(node)?]))
            }
        }
        ValueType::TextList => Decoded::Texts(text_list(node)?),
        ValueType::OptTextList if null => Decoded::OptTexts(None),
        ValueType::OptTextList => Decoded::OptTexts(Some(text_list(node)?)),
        ValueType::Bool => Decoded::Bool(boolean(node)?),
        ValueType::Int => Decoded::Int(int(node)?),
        ValueType::OptInt if null => Decoded::OptInt(None),
        ValueType::OptInt => Decoded::OptInt(Some(int(node)?)),
        ValueType::IntList => {
            let items = list(node)?;
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                out.push(int(item).map_err(|e| at(index, e))?);
            }
            Decoded::Ints(out)
        }
        ValueType::Enum(kind) => match node.resolve() {
            Value::String(name) if kind.accepts(name) => Decoded::Name(name.to_owned()),
            // The JSON text of a string is the string in quotes, as Pandoc prints it.
            _ => {
                return Err((
                    weavon_data::concat3(kind.error_prefix(), " ", &(json_text(node))),
                    node.mark(),
                ));
            }
        },
        ValueType::Constructor(kind) => match node.resolve() {
            Value::String(name) if kind.accepts(name) => Decoded::Name(name.to_owned()),
            Value::String(name) => {
                return Err((
                    weavon_data::concat5(
                        "When parsing Text.Pandoc.App.Opt.",
                        kind.type_name(),
                        " expected a String with the tag of a constructor but got ",
                        name,
                        ".",
                    ),
                    node.mark(),
                ));
            }
            _ => {
                return Err((
                    weavon_data::concat5(
                        "When parsing Text.Pandoc.App.Opt.",
                        kind.type_name(),
                        " expected String but got ",
                        node.type_name(),
                        ".",
                    ),
                    node.mark(),
                ));
            }
        },
        ValueType::Special => Decoded::Special,
    })
}

/// Returns the text of a mapping key as Pandoc keeps it: the source text, so
/// `~` stays `~` and `1.0` stays `1.0`.
pub(super) fn key_text(key: &Node) -> String {
    key.as_str().unwrap_or_default().to_owned()
}

/// Converts a YAML node of the `metadata` key to a literal metadata value.
pub(super) fn meta_value(node: &Node) -> MetaValue {
    match &node.kind {
        Kind::Sequence(items) => MetaValue::MetaList(items.iter().map(meta_value).collect()),
        Kind::Mapping(entries) => {
            let mut map = std::collections::BTreeMap::new();
            for (k, v) in entries {
                map.insert(key_text(k).into_text(), meta_value(v));
            }
            MetaValue::MetaMap(map)
        }
        Kind::Scalar { .. } => match node.as_bool() {
            Some(b) => MetaValue::MetaBool(b),
            None => MetaValue::MetaString(node.text_form().unwrap_or_default().into_text()),
        },
    }
}
