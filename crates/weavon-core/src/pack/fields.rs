//! Typed reads of the JSON objects of a manifest, an index and a plugin descriptor.
//!
//! An object with a repeated key is an error, so that different readers of
//! a signed document cannot take different values from it.

use weavon_ast::SortCold as _;
use weavon_ast::json::{JsonItems, JsonKind, JsonTape, JsonValue};

use crate::revision::Sha256Digest;

pub(super) fn parse(bytes: &[u8], max_values: usize) -> Result<JsonTape<'_>, String> {
    JsonTape::parse_with_max_values(bytes, max_values).map_err(|error| error.to_string())
}

#[cold]
#[inline(never)]
pub(super) fn invalid(field: &str, value: &str, rule: &str) -> String {
    format!("The {field} {value:?} {rule}")
}

pub(super) fn first_repeat(mut items: Vec<&str>) -> Option<&str> {
    items.sort_cold();
    items
        .windows(2)
        .find(|pair| pair[0] == pair[1])
        .map(|pair| pair[0])
}

pub(super) struct Object<'t> {
    what: &'static str,
    entries: Vec<(&'t str, JsonValue<'t>)>,
}

impl<'t> Object<'t> {
    pub(super) fn new(value: JsonValue<'t>, what: &'static str) -> Result<Object<'t>, String> {
        if value.kind() != JsonKind::Object {
            return Err(weavon_ast::join_text!(what, " is not a JSON object."));
        }
        let mut entries = Vec::new();
        let mut keys = Vec::new();
        for (key, value) in value.entries() {
            entries.push((key, value));
            keys.push(key);
        }
        if let Some(key) = first_repeat(keys) {
            return Err(format!("{what} has the key {key:?} two times."));
        }
        Ok(Object { what, entries })
    }

    fn required(&self, key: &str) -> Result<JsonValue<'t>, String> {
        self.entries
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| *value)
            .ok_or_else(|| self.missing(key))
    }

    pub(super) fn only(&self, keys: &[&str]) -> Result<(), String> {
        match self.entries.iter().find(|(key, _)| !keys.contains(key)) {
            Some((key, _)) => Err(self.unknown(key)),
            None => Ok(()),
        }
    }

    #[cold]
    #[inline(never)]
    fn unknown(&self, key: &str) -> String {
        format!("{} has the unknown key {key:?}.", self.what)
    }

    #[cold]
    #[inline(never)]
    fn missing(&self, key: &str) -> String {
        format!("{} has no key {key:?}.", self.what)
    }

    #[cold]
    #[inline(never)]
    fn empty(&self, key: &str) -> String {
        format!("{} has an empty value for the key {key:?}.", self.what)
    }

    #[cold]
    #[inline(never)]
    fn wrong_type(&self, key: &str, expected: &str) -> String {
        format!(
            "{} has the key {key:?}, but its value is not {expected}.",
            self.what
        )
    }

    pub(super) fn str(&self, key: &str) -> Result<&'t str, String> {
        self.required(key)?
            .as_str()
            .ok_or_else(|| self.wrong_type(key, "a string"))
    }

    pub(super) fn non_empty_str(&self, key: &str) -> Result<&'t str, String> {
        let text = self.str(key)?;
        if text.is_empty() {
            Err(self.empty(key))
        } else {
            Ok(text)
        }
    }

    pub(super) fn optional_str(&self, key: &str) -> Result<Option<&'t str>, String> {
        if self.entries.iter().any(|(name, _)| *name == key) {
            self.str(key).map(Some)
        } else {
            Ok(None)
        }
    }

    pub(super) fn u64(&self, key: &str) -> Result<u64, String> {
        match self.required(key)?.kind() {
            JsonKind::Number(text) if text.bytes().all(|byte| byte.is_ascii_digit()) => text
                .parse()
                .map_err(|_| self.wrong_type(key, "an integer that fits in 64 bits")),
            _ => Err(self.wrong_type(key, "an integer of zero or more")),
        }
    }

    pub(super) fn sha256(&self, key: &str) -> Result<Sha256Digest, String> {
        self.str(key)?
            .parse()
            .map_err(|_| self.wrong_type(key, "64 lowercase hexadecimal digits"))
    }

    pub(super) fn array(&self, key: &str) -> Result<JsonItems<'t>, String> {
        let value = self.required(key)?;
        if value.kind() == JsonKind::Array {
            Ok(value.items())
        } else {
            Err(self.wrong_type(key, "an array"))
        }
    }
}
