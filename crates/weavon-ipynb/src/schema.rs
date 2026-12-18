use std::collections::BTreeMap;
use weavon_core::shared::IntoText;

use weavon_ast::sort::SortCold;
use weavon_ast::{
    MetaValue,
    json::{JsonItems, JsonKind, JsonValue},
};
use weavon_core::{Error, Result};

/// JSON object fields in key order.
#[derive(Default)]
pub(crate) struct Object<'a>(Vec<(&'a str, JsonValue<'a>)>);

impl<'a> Object<'a> {
    pub(crate) fn get(&self, key: &str) -> Option<&JsonValue<'a>> {
        let idx = self.0.binary_search_by(|(k, _)| (*k).cmp(key)).ok()?;
        Some(&self.0[idx].1)
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = &&'a str> {
        self.0.iter().map(|(k, _)| k)
    }

    pub(crate) fn retain(&mut self, mut f: impl FnMut(&&'a str, &mut JsonValue<'a>) -> bool) {
        self.0.retain_mut(|(k, v)| f(&*k, v));
    }
}

impl<'a> FromIterator<(&'a str, JsonValue<'a>)> for Object<'a> {
    fn from_iter<T: IntoIterator<Item = (&'a str, JsonValue<'a>)>>(iter: T) -> Self {
        let mut out: Vec<_> = iter.into_iter().collect();
        out.reverse();
        out.sort_cold_by_key(|&(key, _)| key);
        out.dedup_by_key(|pair| pair.0);
        Self(out)
    }
}

impl<'b, 'a> IntoIterator for &'b Object<'a> {
    type Item = &'b (&'a str, JsonValue<'a>);
    type IntoIter = std::slice::Iter<'b, (&'a str, JsonValue<'a>)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<'a> IntoIterator for Object<'a> {
    type Item = (&'a str, JsonValue<'a>);
    type IntoIter = std::vec::IntoIter<(&'a str, JsonValue<'a>)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

pub(crate) fn decoding(message: &str) -> Error {
    Error::IpynbDecoding(message.into_text())
}

pub(crate) fn invalid() -> Error {
    decoding("Error in $: expected nbformat <= 3")
}

pub(crate) fn budget_error() -> Error {
    decoding("Notebook exceeds the conversion size limit")
}

pub(crate) fn charge(budget: &mut usize, size: usize) -> Result<()> {
    *budget = budget.checked_sub(size).ok_or_else(budget_error)?;
    Ok(())
}

pub(crate) fn object(value: JsonValue<'_>) -> Result<Object<'_>> {
    if value.kind() != JsonKind::Object {
        return Err(invalid());
    }
    Ok(fields(value))
}

fn fields(value: JsonValue<'_>) -> Object<'_> {
    let mut fields: Vec<_> = value.entries().collect();
    fields.sort_cold_by_key(|&(key, _)| key);
    fields.dedup_by_key(|pair| pair.0);
    Object(fields)
}

pub(crate) fn array(value: JsonValue<'_>) -> Result<JsonItems<'_>> {
    if value.kind() != JsonKind::Array {
        return Err(invalid());
    }
    Ok(value.items())
}

pub(crate) fn integer(value: JsonValue<'_>) -> Option<i64> {
    let JsonKind::Number(source) = value.kind() else {
        return None;
    };
    source.parse().ok().or_else(|| {
        number(source, NumberFormat::Meta, &mut 64)
            .ok()?
            .parse()
            .ok()
    })
}

pub(crate) fn text(value: JsonValue<'_>) -> Result<String> {
    if let Some(text) = value.as_str() {
        return Ok(text.into());
    }
    array(value)?
        .map(|item| item.as_str().ok_or_else(invalid))
        .collect()
}

pub(crate) fn validate_text(value: JsonValue<'_>) -> Result<()> {
    if value.as_str().is_some() || array(value)?.all(|item| item.as_str().is_some()) {
        Ok(())
    } else {
        Err(invalid())
    }
}

// These iterators visit only one level of the tape at a time.
enum Children<'a> {
    Object(std::vec::IntoIter<(&'a str, JsonValue<'a>)>),
    Array(JsonItems<'a>),
}

impl<'a> Iterator for Children<'a> {
    type Item = (Option<&'a str>, JsonValue<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Object(items) => items.next().map(|(key, value)| (Some(key), value)),
            Self::Array(items) => items.next().map(|value| (None, value)),
        }
    }
}

pub(crate) fn metadata(root: JsonValue<'_>, budget: &mut usize) -> Result<MetaValue> {
    enum Container {
        Object(BTreeMap<weavon_ast::Text, MetaValue>),
        Array(Vec<MetaValue>),
    }
    let mut frames = Vec::new();
    let mut next = Some((None, root));
    loop {
        let (key, built) = if let Some((key, value)) = next {
            charge(budget, 1 + key.map_or(0, str::len))?;
            let built = match value.kind() {
                JsonKind::Object => {
                    frames.push((
                        key,
                        Children::Object(fields(value).into_iter()),
                        Container::Object(BTreeMap::new()),
                    ));
                    next = frames.last_mut().and_then(|(_, items, _)| items.next());
                    continue;
                }
                JsonKind::Array => {
                    frames.push((
                        key,
                        Children::Array(value.items()),
                        Container::Array(Vec::new()),
                    ));
                    next = frames.last_mut().and_then(|(_, items, _)| items.next());
                    continue;
                }
                JsonKind::String(text) => {
                    charge(budget, text.len())?;
                    MetaValue::MetaString(text.into_text())
                }
                JsonKind::Bool(flag) => MetaValue::MetaBool(flag),
                JsonKind::Number(source) => {
                    MetaValue::MetaString(number(source, NumberFormat::Meta, budget)?.into_text())
                }
                JsonKind::Null => MetaValue::MetaString(Default::default()),
            };
            (key, built)
        } else if let Some((key, _, container)) = frames.pop() {
            let built = match container {
                Container::Object(fields) => MetaValue::MetaMap(fields),
                Container::Array(items) => MetaValue::MetaList(items),
            };
            (key, built)
        } else {
            return Err(invalid());
        };
        let Some((_, items, container)) = frames.last_mut() else {
            return Ok(built);
        };
        match container {
            Container::Object(fields) => {
                fields.insert(key.ok_or_else(invalid)?.into_text(), built);
            }
            Container::Array(values) => values.push(built),
        }
        next = items.next();
    }
}

pub(crate) fn encode(
    root: JsonValue<'_>,
    mode: NumberFormat,
    budget: &mut usize,
) -> Result<String> {
    let mut out = String::new();
    let mut frames = Vec::new();
    let mut next = Some((None, root));
    while let Some((key, value)) = next {
        charge(budget, 1)?;
        if let Some(key) = key {
            push_string(&mut out, key, budget)?;
            out.push(':');
        }
        match value.kind() {
            JsonKind::Object => {
                out.push('{');
                frames.push((Children::Object(fields(value).into_iter()), '}', true));
            }
            JsonKind::Array => {
                out.push('[');
                frames.push((Children::Array(value.items()), ']', true));
            }
            JsonKind::String(text) => push_string(&mut out, text, budget)?,
            JsonKind::Bool(flag) => out.push_str(if flag { "true" } else { "false" }),
            JsonKind::Number(source) => out.push_str(&number(source, mode, budget)?),
            JsonKind::Null => out.push_str("null"),
        }
        next = None;
        while let Some((items, end, first)) = frames.last_mut() {
            if let Some(item) = items.next() {
                if !*first {
                    out.push(',');
                }
                *first = false;
                next = Some(item);
                break;
            }
            out.push(*end);
            frames.pop();
        }
    }
    Ok(out)
}

fn push_string(out: &mut String, text: &str, budget: &mut usize) -> Result<()> {
    if text.len().saturating_add(2) > *budget {
        return Err(budget_error());
    }
    let start = out.len();
    weavon_ast::json::write_escaped_str(out, text);
    charge(budget, out.len() - start)?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NumberFormat {
    Meta,
    Compact,
    Pretty,
}

fn number(source: &str, mode: NumberFormat, budget: &mut usize) -> Result<String> {
    let (sign, unsigned) = source.strip_prefix('-').map_or(("", source), |s| ("-", s));
    let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let exponent = exponent
        .parse::<i64>()
        .ok()
        .and_then(|n| n.checked_sub(fraction.len() as i64))
        .ok_or_else(budget_error)?;
    let digits = weavon_ast::join_text!(whole, fraction);
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        let integer = match mode {
            NumberFormat::Meta => true,
            NumberFormat::Compact => (0..=1024).contains(&exponent),
            NumberFormat::Pretty => exponent >= 0,
        };
        let result = if integer { "0" } else { "0.0" };
        charge(budget, result.len())?;
        return Ok(result.into());
    }
    let significant = digits.trim_end_matches('0');
    let count = significant.len();
    let point = exponent
        .checked_add(digits.len() as i64)
        .ok_or_else(budget_error)?;
    let force_exponent =
        mode == NumberFormat::Pretty && (point > 20 || (point == 20 && significant != "1"));
    let integer = !force_exponent
        && match mode {
            NumberFormat::Meta => point >= count as i64,
            NumberFormat::Compact | NumberFormat::Pretty => (0..=1024).contains(&exponent),
        };
    if integer {
        let point = usize::try_from(point).map_err(|_| budget_error())?;
        charge(budget, point.saturating_add(sign.len()))?;
        let mut result = weavon_ast::join_text!(sign, significant);
        result.extend(std::iter::repeat_n('0', point - count));
        return Ok(result);
    }
    if !force_exponent && (0..=7).contains(&point) {
        let point = point as usize;
        charge(budget, count.max(point).saturating_add(sign.len() + 2))?;
        let mut result = String::from(sign);
        if point == 0 {
            result.push_str("0.");
            result.push_str(significant);
        } else if point < count {
            let (left, right) = significant.split_at(point);
            result.push_str(left);
            result.push('.');
            result.push_str(right);
        } else {
            result.push_str(significant);
            result.extend(std::iter::repeat_n('0', point - count));
            result.push_str(".0");
        }
        Ok(result)
    } else {
        charge(budget, count.saturating_add(24))?;
        let (first, rest) = significant.split_at(1);
        let rest = if rest.is_empty() { "0" } else { rest };
        Ok(format!(
            "{sign}{first}.{rest}e{}",
            point.checked_sub(1).ok_or_else(budget_error)?
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon_ast::json::parse_value;

    #[test]
    fn notebook_objects_sort_keys_and_keep_the_first_value() {
        let tape = parse_value(r#"{"z":"first","a":"other","z":"last"}"#, 8).unwrap();
        let fields = object(tape.root()).unwrap();
        let keys: Vec<_> = fields.keys().copied().collect();
        assert_eq!(keys, ["a", "z"]);
        assert_eq!(fields.get("z").and_then(|v| v.as_str()), Some("first"));

        let fields: Object<'_> = tape.root().entries().collect();
        let keys: Vec<_> = fields.keys().copied().collect();
        assert_eq!(keys, ["a", "z"]);
        assert_eq!(fields.get("z").and_then(|v| v.as_str()), Some("last"));
    }
}
