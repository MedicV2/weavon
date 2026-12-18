//! The operations of `AttributeList` objects.

use super::*;
use weavon_ast::slicing::EditExt as _;

pub(super) fn attributes(cx: &Cx, arguments: &[Value]) -> Peek<Vec<Value>> {
    let lua = cx.lua;
    let operation = name_argument(arguments, 0)?;
    let object = argument(arguments, 1);
    let Some(pairs) = attribute_list_pairs(&object) else {
        return Err(mismatch("AttributeList", &object).thrown());
    };
    let key = argument(arguments, 2);
    let pair_value = |pair: &(Text, Text)| -> Peek<Value> {
        let items = vec![push::text(lua, &pair.0)?, push::text(lua, &pair.1)?];
        Ok(Value::Table(push::seq(lua, items)?))
    };
    match operation.as_str() {
        "len" => Ok(vec![Value::Integer(pairs.len() as i64)]),
        "pairs" => {
            let mut items = Vec::with_capacity(pairs.len());
            for pair in &pairs {
                items.push(pair_value(pair)?);
            }
            Ok(vec![Value::Table(push::seq(lua, items)?)])
        }
        "index" => match &key {
            Value::String(name) => {
                let name = name.text();
                match pairs.iter().find(|(k, _)| *k == name) {
                    Some((_, value)) => Ok(vec![push::text(lua, value)?]),
                    None => Ok(vec![Value::Nil]),
                }
            }
            Value::Integer(_) | Value::Number(_) => {
                let index = cx.integral(&key).map_err(PeekError::thrown)?;
                let item = usize::try_from(index.wrapping_sub(1))
                    .ok()
                    .and_then(|index| pairs.get(index));
                match item {
                    Some(pair) => Ok(vec![pair_value(pair)?]),
                    None => Ok(vec![Value::Nil]),
                }
            }
            _ => Ok(vec![Value::Nil]),
        },
        "newindex" => {
            let value = argument(arguments, 3);
            let updated = set_attribute(cx, pairs, &key, &value)?;
            set_attribute_list(&object, SAttributeList::new(cx, updated)?);
            Ok(Vec::new())
        }
        other => Err(PeekError::throw(weavon_ast::join_text!(
            "internal error: unknown operation ",
            other
        ))),
    }
}

/// The new value of an attribute: a string, or a pair of a key and a value.
enum Attribute {
    Value(Text),
    Pair(Text, Text),
}

/// Sets, replaces or removes one attribute, as the `__newindex` function
/// of `AttributeList` in `pandoc-lua-marshal` does.
fn set_attribute(
    cx: &Cx,
    mut pairs: Vec<(Text, Text)>,
    key: &Value,
    value: &Value,
) -> Peek<Vec<(Text, Text)>> {
    let call = Call {
        cx,
        name: "",
        arguments: std::slice::from_ref(value),
    };
    let new = call.optional(0, "value", |v| match cx.text(v) {
        Ok(text) => Ok(Attribute::Value(text)),
        Err(err) if err.is_failure() => {
            let table = match v {
                Value::Table(table) => table,
                other => return Err(mismatch("table", other).thrown()),
            };
            let key = cx.text(&push::raw_get_index(table, 1)?)?;
            let item = cx.text(&push::raw_get_index(table, 2)?)?;
            Ok(Attribute::Pair(key, item))
        }
        Err(thrown) => Err(thrown),
    })?;
    let fail = |message: &str| Err(PeekError::throw(message.to_string()));
    match key {
        Value::String(name) => {
            let name = name.text();
            let position = pairs.iter().position(|(k, _)| *k == name);
            match (position, new) {
                (Some(index), None) => {
                    pairs.remove_at(index);
                }
                (Some(index), Some(Attribute::Value(text))) => {
                    if let Some(pair) = pairs.get_mut(index) {
                        pair.1 = text;
                    }
                }
                (None, None) => {}
                (None, Some(Attribute::Value(text))) => pairs.push((name, text)),
                (_, Some(Attribute::Pair(..))) => return fail("invalid attribute value"),
            }
        }
        Value::Integer(_) | Value::Number(_) => {
            let index = cx.integral(key).map_err(PeekError::thrown)?;
            // The index wraps around as an `Int` of Haskell does, and an
            // index below 1 means the first pair.
            let position = usize::try_from(index.wrapping_sub(1).max(0))
                .ok()
                .filter(|index| *index < pairs.len());
            if let Some(index) = position {
                match new {
                    None => {
                        pairs.remove_at(index);
                    }
                    Some(Attribute::Pair(k, v)) => {
                        if let Some(pair) = pairs.get_mut(index) {
                            *pair = (k, v);
                        }
                    }
                    Some(Attribute::Value(text)) => {
                        if let Some(pair) = pairs.get_mut(index) {
                            pair.1 = text;
                        }
                    }
                }
            } else {
                match new {
                    None => {}
                    Some(Attribute::Pair(k, v)) => pairs.push((k, v)),
                    Some(Attribute::Value(_)) => {
                        return fail(
                            "trying to set an attribute key-value pair, \
                             but got a single string instead.",
                        );
                    }
                }
            }
        }
        _ => return fail("invalid attribute key"),
    }
    Ok(pairs)
}
