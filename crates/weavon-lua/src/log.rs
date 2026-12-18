//! Log operations and the Lua representation of a log message.

use mlua::{Lua, UserData, UserDataFields, Value};
use weavon_core::{LogMessage, SourcePos};

use crate::construct::Call;
use crate::filter::caller_position;
use crate::host::Host;
use crate::object::typed_fields;
use crate::peek::{Peek, PeekError, mismatch};
use crate::runtime::Mode;
use crate::{json, push};

const TEXT_BLOCK_BYTES: usize = 160;
const LOG_ENTRY_BYTES: usize = 2 * std::mem::size_of::<LogMessage>() + TEXT_BLOCK_BYTES;

pub(crate) fn keep_log_message(
    lua: &Lua,
    mode: Mode,
    bytes: usize,
    position: Option<&SourcePos>,
) -> mlua::Result<()> {
    crate::vfs::charge_bytes(lua, bytes)?;
    if mode != Mode::Full {
        let source = position.map_or(0, |position| position.source.len());
        crate::tree::keep_lua(
            lua,
            bytes.saturating_add(source).saturating_add(LOG_ENTRY_BYTES),
        )?;
    }
    Ok(())
}

struct LuaLogMessage(LogMessage);

impl UserData for LuaLogMessage {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        typed_fields(fields, "LogMessage", &["__tojson"]);
    }
}

pub(crate) struct LuaError(pub(crate) mlua::LuaString);

impl UserData for LuaError {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        typed_fields(fields, "PandocError", &[]);
    }
}

pub(crate) fn call(host: &Host, call: &Call) -> Peek<Vec<Value>> {
    let lua = host.cx.lua;
    weavon_ast::match_name! { call.name,
        "error" => {
            let text = call.text(0, "message")?;
            Ok(vec![Value::UserData(
                lua.create_userdata(LuaError(lua.create_string(text)?))?,
            )])
        },
        "info" | "warn" => {
            let text = call.text(0, "message")?;
            let position = caller_position(lua);
            keep_log_message(lua, host.environment.mode, text.len(), position.as_ref())?;
            let message = if call.name == "info" {
                LogMessage::ScriptingInfo(text, position)
            } else {
                LogMessage::ScriptingWarning(text, position)
            };
            host.context(|context| {
                context.report(message);
                Ok(vec![])
            })
        },
        "hold" => host.context(|context| {
            context.hold_messages();
            Ok(vec![])
        }),
        "release" | "list" => {
            let messages = host.context(|context| {
                Ok(if call.name == "release" {
                    context.release_messages().into_iter().rev().collect()
                } else {
                    context.log().to_vec()
                })
            })?;
            let mut values = Vec::with_capacity(messages.len());
            for message in messages {
                values.push(Value::UserData(
                    lua.create_userdata(LuaLogMessage(message))?,
                ));
            }
            Ok(vec![push::list_of(lua, "List", values)?])
        },
        "set" => Err(PeekError::string_error(
            "Cannot set unknown property.".into(),
        )),
        operation => {
            let value = call.argument(0);
            let Value::UserData(data) = &value else {
                return Err(mismatch("LogMessage", &value));
            };
            let message = data.borrow::<LuaLogMessage>()?;
            match operation {
                "get" => Ok(vec![push::text(lua, &message.0.text())?]),
                "tostring" => Ok(vec![push::text(
                    lua,
                    &format!("LogMessage: {:p}", data.to_pointer()),
                )?]),
                "__tojson" => {
                    let args = [Value::Table(fields(lua, &message.0)?)];
                    json::call(
                        &Call {
                            arguments: &args,
                            ..*call
                        },
                        "encode",
                    )
                }
                other => Err(crate::host::missing("pandoc.log", other)),
            }
        }
    }
}

fn log_message_kind(message: &LogMessage) -> &'static str {
    use LogMessage::*;
    match message {
        SkippedContent(..) => "SkippedContent",
        IgnoredElement(..) => "IgnoredElement",
        DuplicateLinkReference(..) => "DuplicateLinkReference",
        DuplicateNoteReference(..) => "DuplicateNoteReference",
        NoteDefinedButNotUsed(..) => "NoteDefinedButNotUsed",
        DuplicateIdentifier(..) => "DuplicateIdentifier",
        ReferenceNotFound(..) => "ReferenceNotFound",
        CircularReference(..) => "CircularReference",
        UndefinedToggle(..) => "UndefinedToggle",
        ParsingUnescaped(..) => "ParsingUnescaped",
        CouldNotLoadIncludeFile(..) => "CouldNotLoadIncludeFile",
        CouldNotParseIncludeFile(..) => "CouldNotParseIncludeFile",
        MacroAlreadyDefined(..) => "MacroAlreadyDefined",
        InlineNotRendered(..) => "InlineNotRendered",
        BlockNotRendered(..) => "BlockNotRendered",
        DocxParserWarning(..) => "DocxParserWarning",
        PowerpointTemplateWarning(..) => "PowerpointTemplateWarning",
        IgnoredIoError(..) => "IgnoredIoError",
        CouldNotFetchResource(..) => "CouldNotFetchResource",
        CouldNotDetermineImageSize(..) => "CouldNotDetermineImageSize",
        CouldNotConvertImage(..) => "CouldNotConvertImage",
        CouldNotDetermineMimeType(..) => "CouldNotDetermineMimeType",
        CouldNotConvertTexMath(..) => "CouldNotConvertTexMath",
        CouldNotParseCss(..) => "CouldNotParseCss",
        Fetching(..) => "Fetching",
        Extracting(..) => "Extracting",
        LoadedResource(..) => "LoadedResource",
        ScriptingInfo(..) => "ScriptingInfo",
        ScriptingWarning(..) => "ScriptingWarning",
        NoTitleElement(..) => "NoTitleElement",
        NoLangSpecified => "NoLangSpecified",
        InvalidLang(..) => "InvalidLang",
        CouldNotHighlight(..) => "CouldNotHighlight",
        MissingCharacter(..) => "MissingCharacter",
        Deprecated(..) => "Deprecated",
        NoTranslation(..) => "NoTranslation",
        CouldNotLoadTranslations(..) => "CouldNotLoadTranslations",
        UnusualConversion(..) => "UnusualConversion",
        UnexpectedXmlElement(..) => "UnexpectedXmlElement",
        UnknownOrgExportOption(..) => "UnknownOrgExportOption",
        CouldNotDeduceFormat(..) => "CouldNotDeduceFormat",
        RunningFilter(..) => "RunningFilter",
        FilterCompleted(..) => "FilterCompleted",
        CiteprocWarning(..) => "CiteprocWarning",
        AtxHeadingInLhs(..) => "AtxHeadingInLhs",
        EnvironmentVariableUndefined(..) => "EnvironmentVariableUndefined",
        DuplicateAttribute(..) => "DuplicateAttribute",
        NotUtf8Encoded(..) => "NotUTF8Encoded",
        MakePdfInfo(..) => "MakePdfInfo",
        MakePdfWarning(..) => "MakePdfWarning",
        UnclosedDiv(..) => "UnclosedDiv",
        UnsupportedCodePage(..) => "UnsupportedCodePage",
        YamlWarning(..) => "YamlWarning",
    }
}

fn fields(lua: &Lua, message: &LogMessage) -> mlua::Result<mlua::Table> {
    use LogMessage::*;
    let fields = lua.create_table()?;
    push::raw_set_text(lua, &fields, "type", log_message_kind(message))?;
    push::raw_set_text(lua, &fields, "verbosity", message.level().label())?;
    push::raw_set_text(lua, &fields, "pretty", message.text().as_str())?;
    match message {
        ScriptingInfo(text, position) | ScriptingWarning(text, position) => {
            push::raw_set_text(lua, &fields, "message", text.as_str())?;
            if let Some(position) = position {
                push::raw_set_text(lua, &fields, "source", position.source.as_str())?;
                push::raw_set_value(&fields, "line", Value::Integer(i64::from(position.line)))?;
                push::raw_set_value(
                    &fields,
                    "column",
                    Value::Integer(i64::from(position.column)),
                )?;
            }
        }
        CouldNotFetchResource(path, message) => {
            push::raw_set_text(lua, &fields, "path", path.as_str())?;
            push::raw_set_text(lua, &fields, "message", message.as_str())?;
        }
        Extracting(path) => push::raw_set_text(lua, &fields, "path", path.as_str())?,
        Fetching(url) => push::raw_set_text(lua, &fields, "path", url.as_str())?,
        RunningFilter(filter) => push::raw_set_text(lua, &fields, "path", filter.as_str())?,
        FilterCompleted(filter, time) => {
            push::raw_set_text(lua, &fields, "path", filter.as_str())?;
            push::raw_set_text(lua, &fields, "milliseconds", &time.to_string())?;
        }
        LoadedResource(original, found) => {
            push::raw_set_text(lua, &fields, "for", original.as_str())?;
            push::raw_set_text(lua, &fields, "from", found.as_str())?;
        }
        NotUtf8Encoded(source) => push::raw_set_text(lua, &fields, "source", source.as_str())?,
        CouldNotDeduceFormat(extensions, format) => {
            push::raw_set_value(
                &fields,
                "extensions",
                crate::module::string_list(lua, extensions)?,
            )?;
            push::raw_set_text(lua, &fields, "format", format.as_str())?;
        }
        _ => {}
    }
    Ok(fields)
}
