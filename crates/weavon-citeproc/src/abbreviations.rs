//! Abbreviations for the short form of variables: a port of `Abbreviations`
//! and `lookupAbbreviation` of `Citeproc.Types` (`citeproc` 0.14.1.1).

use weavon_ast::Inline;
use weavon_ast::slicing::EditExt as _;

use crate::json::{DecodeError, Json, text};
use crate::output;
use crate::reference::{Val, Variable, VariableType};

/// The abbreviations of each variable: a map from a value to its
/// abbreviation. Variables and values compare without case.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Abbreviations(Vec<(Variable, Vec<(Variable, String)>)>);

fn upsert_sorted<K: Ord, V>(entries: &mut Vec<(K, V)>, key: K, value: V) {
    match entries.binary_search_by(|(k, _)| k.cmp(&key)) {
        Ok(idx) => entries[idx].1 = value,
        Err(idx) => entries.insert_at(idx, (key, value)),
    }
}

impl Abbreviations {
    /// Reads `{"default": {VARIABLE: {VALUE: ABBREVIATION}}}`.
    pub fn from_json(value: &Json) -> Result<Abbreviations, DecodeError> {
        let Json::Object(root) = value else {
            return Err(DecodeError::mismatch_in("Abbreviations", "Object", value));
        };
        let Some(default) = crate::json::get(root, "default") else {
            return Err(DecodeError::new("key \"default\" not found"));
        };
        let Json::Object(variables) = default else {
            return Err(DecodeError::mismatch("Object", default).at_key("default"));
        };
        let mut out = Vec::new();
        for (variable, values) in variables {
            let Json::Object(values) = values else {
                return Err(DecodeError::mismatch("Object", values)
                    .at_key(variable)
                    .at_key("default"));
            };
            let mut map = Vec::new();
            for (key, abbreviation) in values {
                let abbreviation = text(abbreviation)
                    .map_err(|e| e.at_key(key).at_key(variable).at_key("default"))?;
                upsert_sorted(&mut map, Variable::new(key), abbreviation.to_owned());
            }
            upsert_sorted(&mut out, Variable::new(variable), map);
        }
        Ok(Abbreviations(out))
    }

    /// `lookupAbbreviation`: number variables use the map `number`.
    pub fn lookup(&self, variable: &str, value: &Val<Vec<Inline>>) -> Option<Val<Vec<Inline>>> {
        let variable = Variable::new(variable);
        let key = if variable.kind() == VariableType::Number {
            Variable::new("number")
        } else {
            variable
        };
        let values = self
            .0
            .binary_search_by(|(k, _)| k.cmp(&key))
            .ok()
            .map(|idx| &self.0[idx].1)?;
        let text = match value {
            Val::Text(t) => t.clone(),
            Val::Fancy(x) => output::stringify(x).into_string(),
            Val::Num(n) => n.to_string(),
            Val::Names(_) | Val::Date(_) => return None,
        };
        let text_var = Variable::new(&text);
        values
            .binary_search_by(|(k, _)| k.cmp(&text_var))
            .ok()
            .map(|idx| Val::Text(values[idx].1.clone()))
    }
}
