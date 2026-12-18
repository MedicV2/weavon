//! Access to the conversion's media bag.

use std::collections::HashMap;
use std::fmt::Write;
use std::path::Path;
use weavon_core::shared::IntoText;

use mlua::{Lua, Value};
use weavon_archive::{fetch, media, mime};
use weavon_ast::{Inline, Target, Text, walk::walk_inlines_mut};
use weavon_core::{Context, LogMessage, MediaItem, error::io_error};

use crate::construct::Call;
use crate::host::Host;
use crate::peek::{Cx, Peek, PeekError, is_none, mismatch};
use crate::tree::{AstAlloc, alloc_peek, check_can_alloc_peek};
use crate::{push, walk::check_document};

/// Tracks live bytes inserted into `context.media` by this Lua state so
/// mediabag growth counts against `RuntimeLimits::max_memory`.
#[derive(Default)]
struct MediaAllocs(HashMap<Text, AstAlloc>);

fn media_item_bytes(path: &str, mime: &str, contents_len: usize) -> usize {
    path.len()
        .saturating_add(mime.len())
        .saturating_add(contents_len)
        .saturating_add(contents_len / 5)
        .saturating_add(64)
}

fn ensure_media_allocs(lua: &Lua) {
    if lua.app_data_ref::<MediaAllocs>().is_none() {
        lua.set_app_data(MediaAllocs::default());
    }
}

fn account_media_insert(cx: &Cx, path: &Text, new_bytes: usize) -> Peek<Option<AstAlloc>> {
    ensure_media_allocs(cx.lua);
    let old_bytes = cx
        .lua
        .app_data_ref::<MediaAllocs>()
        .and_then(|allocs| allocs.0.get(path).map(AstAlloc::bytes))
        .unwrap_or(0);
    if new_bytes > old_bytes {
        check_can_alloc_peek(cx, new_bytes - old_bytes)?;
    }
    if let Some(mut allocs) = cx.lua.app_data_mut::<MediaAllocs>() {
        allocs.0.remove(path);
    }
    alloc_peek(cx, new_bytes)
}

fn record_media_alloc(lua: &Lua, path: Text, alloc: Option<AstAlloc>) {
    if let Some(alloc) = alloc {
        ensure_media_allocs(lua);
        if let Some(mut allocs) = lua.app_data_mut::<MediaAllocs>() {
            allocs.0.insert(path, alloc);
        }
    }
}

fn release_media_alloc(lua: &Lua, path: &str) {
    if let Some(mut allocs) = lua.app_data_mut::<MediaAllocs>() {
        allocs.0.remove(path);
    }
}

fn clear_media_allocs(lua: &Lua) {
    if let Some(mut allocs) = lua.app_data_mut::<MediaAllocs>() {
        allocs.0.clear();
    }
}

pub(crate) fn bytes(cx: &Cx, value: &Value) -> Peek<mlua::LuaString> {
    cx.lua
        .coerce_string(value.clone())?
        .ok_or_else(|| mismatch("string", value))
}

pub(crate) fn call(host: &Host, call: &Call) -> Peek<Vec<Value>> {
    let cx = call.cx;
    let lua = cx.lua;
    let text = |index, name| call.text(index, name);
    weavon_ast::match_name! { call.name,
        "insert" => {
            let path = text(0, "filepath")?;
            let mime_type = if is_none(&call.argument(1)) {
                Some(text(1, "mimetype")?)
            } else {
                call.opt_text(1, "mimetype")?
            }
            .unwrap_or_else(|| {
                mime::by_path(&path)
                    .unwrap_or("application/octet-stream")
                    .into_text()
            });
            let raw = call.required(2, "contents", |v| bytes(cx, v))?;
            let byte_len = raw.as_bytes().len();
            let new_bytes = media_item_bytes(&path, &mime_type, byte_len);
            crate::runtime::charge_host_work(lua, (byte_len as u64).min(100_000_000))?;
            let alloc = account_media_insert(cx, &path, new_bytes)?;
            let contents = raw.as_bytes().to_vec();
            let key = path.clone();
            host.context(|context| {
                context.media.insert(
                    path,
                    MediaItem {
                        mime_type,
                        contents,
                    },
                );
                Ok(())
            })?;
            record_media_alloc(lua, key, alloc);
            Ok(vec![])
        },
        "lookup" => {
            let path = text(0, "filepath")?;
            let item = host.context(|context| Ok(context.media.get(&path).cloned()))?;
            match item {
                Some(item) => pair(lua, &item.mime_type, &item.contents),
                None => Ok(vec![Value::Nil, Value::Nil]),
            }
        },
        "list" | "items" => {
            if call.name == "items" {
                let total_bytes: usize = host.context(|context| {
                    Ok(context
                        .media
                        .iter()
                        .map(|(_, item)| item.contents.len())
                        .fold(0usize, usize::saturating_add))
                })?;
                check_can_alloc_peek(cx, total_bytes)?;
                crate::runtime::charge_host_work(lua, (total_bytes as u64).min(100_000_000))?;
            }
            let snapshot = host.context(|context| {
                Ok(context
                    .media
                    .iter()
                    .map(|(path, item)| {
                        let contents = (call.name == "items").then(|| item.contents.clone());
                        (
                            path.clone(),
                            item.mime_type.clone(),
                            item.contents.len(),
                            contents,
                        )
                    })
                    .collect::<Vec<_>>())
            })?;
            let mut items = Vec::with_capacity(snapshot.len());
            for (path, mime, len, contents) in snapshot {
                let entry = lua.create_table()?;
                if let Some(contents) = contents {
                    push::raw_set_index(&entry, 1, push::text(lua, &path)?)?;
                    push::raw_set_index(&entry, 2, push::text(lua, &mime)?)?;
                    push::raw_set_index(&entry, 3, Value::String(lua.create_string(contents)?))?;
                } else {
                    push::raw_set_text(lua, &entry, "path", path.as_str())?;
                    push::raw_set_text(lua, &entry, "type", mime.as_str())?;
                    push::raw_set_value(&entry, "length", Value::Integer(len as i64))?;
                }
                items.push(Value::Table(entry));
            }
            Ok(vec![push::list_of(lua, "List", items)?])
        },
        "delete" => {
            let path = text(0, "filepath")?;
            release_media_alloc(lua, &path);
            host.context(|context| {
                context.media.remove(&path);
                Ok(vec![])
            })
        },
        "empty" => {
            clear_media_allocs(lua);
            host.context(|context| {
                context.media = Default::default();
                Ok(vec![])
            })
        },
        "make_data_uri" => {
            let mime = text(0, "mime_type")?;
            let data = call.required(1, "raw_data", |v| bytes(cx, v))?;
            let raw = data.as_bytes();
            let est = if mime.starts_with("text/") {
                raw.len().saturating_mul(3)
            } else {
                raw.len().saturating_mul(2)
            };
            check_can_alloc_peek(cx, est)?;
            crate::runtime::charge_host_work(lua, (raw.len() as u64).min(100_000_000))?;
            Ok(vec![push::text(lua, &data_uri(&mime, &raw))?])
        },
        "fetch" => {
            let source = text(0, "source")?;
            let (bytes, mime) = host.system(|context| fetch_one(host, context, &source))?;
            pair(lua, &mime, &bytes)
        },
        "fill" => {
            let mut doc = call.pandoc(0, "doc")?;
            check_document(cx, &doc)?;
            let mut fill_error: Option<PeekError> = None;
            host.system(|context| {
                walk_inlines_mut(&mut doc, |inline| {
                    if fill_error.is_none()
                        && let Err(err) = fill_image(cx, host, context, inline)
                    {
                        fill_error = Some(err);
                    }
                });
                Ok(())
            })?;
            if let Some(err) = fill_error {
                return Err(err);
            }
            Ok(vec![push::pandoc(lua, &doc)?])
        },
        "write" => {
            let dir = text(0, "dir")?;
            let path = call.opt_text(1, "fp")?;
            host.require_full("pandoc.mediabag.write")?;
            host.system(|context| write_items(context, &dir, path.as_deref()))?;
            Ok(vec![])
        },
        other => Err(crate::host::missing("pandoc.mediabag", other)),
    }
}

fn pair(lua: &Lua, mime: &str, bytes: &[u8]) -> Peek<Vec<Value>> {
    Ok(vec![
        push::text(lua, mime)?,
        Value::String(lua.create_string(bytes)?),
    ])
}

fn data_uri(mime: &str, data: &[u8]) -> String {
    if !mime.starts_with("text/") {
        return format!("data:{mime};base64,{}", media::base64_encode(data));
    }
    let charset = if mime.contains(';') {
        ""
    } else {
        ";charset=utf-8"
    };
    let mut result = weavon_ast::join_text!("data:", mime, "", charset, ",");
    for &byte in data {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            result.push(char::from(byte));
        } else {
            let _ = write!(result, "%{byte:02X}");
        }
    }
    result
}

fn fetch_one(
    host: &Host,
    context: &mut Context,
    source: &str,
) -> Peek<(Vec<u8>, weavon_ast::Text)> {
    fetch::fetch_resource(
        context,
        source,
        &host.environment.resource_path,
        &host.environment.request_headers,
        context.limits.max_resource_size,
    )
    .map_err(|error| PeekError::throw(error.to_string()))
}

#[inline(never)]
fn fill_image(cx: &Cx, host: &Host, context: &mut Context, inline: &mut Inline) -> Peek<()> {
    let Inline::Image(b) = inline else {
        return Ok(());
    };
    let (attr, alt, Target { url: source, title }) = &mut **b;
    if context.media.get(source).is_some() {
        return Ok(());
    }
    match fetch_one(host, context, source) {
        Ok((contents, mime_type)) => {
            let key = fetch::media_key(source, &mime_type, &contents);
            let new_bytes = media_item_bytes(&key, &mime_type, contents.len());
            let alloc = account_media_insert(cx, &key, new_bytes)?;
            let record_key = key.clone();
            context.media.insert(
                key,
                MediaItem {
                    mime_type,
                    contents,
                },
            );
            record_media_alloc(cx.lua, record_key, alloc);
            Ok(())
        }
        Err(_) => {
            let tf = weavon_core::shared::text_from;
            context.report(LogMessage::CouldNotFetchResource(
                source.clone(),
                tf("replacing image with description"),
            ));
            attr.classes.splice(..0, [tf("image"), tf("placeholder")]);
            attr.attributes.splice(
                ..0,
                [
                    (tf("original-image-src"), source.clone()),
                    (tf("original-image-title"), title.clone()),
                ],
            );
            let attr = std::mem::take(attr);
            *inline = Inline::span(attr, std::mem::take(alt));
            Ok(())
        }
    }
}

fn write_items(context: &mut Context, dir: &str, selected: Option<&str>) -> Peek<()> {
    let paths = if let Some(path) = selected {
        if context.media.get(path).is_none() {
            return Err(PeekError::throw(weavon_ast::join_text!(
                "Resource not in mediabag: ",
                path
            )));
        }
        vec![weavon_core::shared::text_from(path)]
    } else {
        context.media.iter().map(|(path, _)| path.clone()).collect()
    };
    for path in paths {
        let Some(item) = context.media.get(&path).cloned() else {
            continue;
        };
        let safe = media::sanitize_media_path(&path, &item.contents);
        let target = Path::new(dir).join(&safe).to_string_lossy().into_owned();
        context.report(LogMessage::Extracting(weavon_core::shared::text_from(
            &target,
        )));
        context
            .host()
            .write_media_file(dir, &safe, &item.contents)
            .map_err(|error| {
                PeekError::throw(io_error(&target, "withBinaryFile", &error).to_string())
            })?;
    }
    Ok(())
}
