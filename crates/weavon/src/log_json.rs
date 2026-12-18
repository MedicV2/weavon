//! The log of a conversion in the JSON form of Pandoc.

use weavon_ast::json::{self, JsonWriter, ToJson};
use weavon_core::{LogMessage, SourcePos};

/// Writes `messages` as the JSON array of Pandoc's `--log` file into
/// `writer`. Each record has `type`, `verbosity`, the fields of the message
/// kind, and `pretty`. `max_depth` limits the nesting of a node that a
/// "not rendered" message shows.
pub fn write_log_array(writer: &mut JsonWriter, messages: &[LogMessage], max_depth: usize) {
    writer.array(|w| {
        for message in messages {
            w.item(|w| {
                w.object(|w| write_log_entry(w, message, max_depth));
            });
        }
    });
}

fn kind(message: &LogMessage) -> &'static str {
    match message {
        LogMessage::NotUtf8Encoded(..) => "NotUTF8Encoded",
        LogMessage::CouldNotDeduceFormat(..) => "CouldNotDeduceFormat",
        LogMessage::LoadedResource(..) => "LoadedResource",
        LogMessage::NoTitleElement(..) => "NoTitleElement",
        LogMessage::NoLangSpecified => "NoLangSpecified",
        LogMessage::InvalidLang(..) => "InvalidLang",
        LogMessage::RunningFilter(..) => "RunningFilter",
        LogMessage::FilterCompleted(..) => "FilterCompleted",
        LogMessage::Deprecated(..) => "Deprecated",
        LogMessage::NoTranslation(..) => "NoTranslation",
        LogMessage::CouldNotLoadTranslations(..) => "CouldNotLoadTranslations",
        LogMessage::CiteprocWarning(..) => "CiteprocWarning",
        LogMessage::CouldNotFetchResource(..) => "CouldNotFetchResource",
        LogMessage::CouldNotDetermineImageSize(..) => "CouldNotDetermineImageSize",
        LogMessage::CouldNotConvertImage(..) => "CouldNotConvertImage",
        LogMessage::Fetching(..) => "Fetching",
        LogMessage::Extracting(..) => "Extracting",
        LogMessage::CouldNotDetermineMimeType(..) => "CouldNotDetermineMimeType",
        LogMessage::NoteDefinedButNotUsed(..) => "NoteDefinedButNotUsed",
        LogMessage::SkippedContent(..) => "SkippedContent",
        LogMessage::DuplicateLinkReference(..) => "DuplicateLinkReference",
        LogMessage::DuplicateNoteReference(..) => "DuplicateNoteReference",
        LogMessage::DuplicateIdentifier(..) => "DuplicateIdentifier",
        LogMessage::ReferenceNotFound(..) => "ReferenceNotFound",
        LogMessage::CircularReference(..) => "CircularReference",
        LogMessage::UndefinedToggle(..) => "UndefinedToggle",
        LogMessage::ParsingUnescaped(..) => "ParsingUnescaped",
        LogMessage::CouldNotLoadIncludeFile(..) => "CouldNotLoadIncludeFile",
        LogMessage::CouldNotParseIncludeFile(..) => "CouldNotParseIncludeFile",
        LogMessage::MacroAlreadyDefined(..) => "MacroAlreadyDefined",
        LogMessage::ScriptingInfo(..) => "ScriptingInfo",
        LogMessage::ScriptingWarning(..) => "ScriptingWarning",
        LogMessage::YamlWarning(..) => "YamlWarning",
        LogMessage::CouldNotConvertTexMath(..) => "CouldNotConvertTeXMath",
        LogMessage::IgnoredElement(..) => "IgnoredElement",
        LogMessage::InlineNotRendered(..) => "InlineNotRendered",
        LogMessage::BlockNotRendered(..) => "BlockNotRendered",
        LogMessage::DocxParserWarning(..) => "DocxParserWarning",
        LogMessage::PowerpointTemplateWarning(..) => "PowerpointTemplateWarning",
        LogMessage::IgnoredIoError(..) => "IgnoredIOError",
        LogMessage::CouldNotParseCss(..) => "CouldNotParseCSS",
        LogMessage::CouldNotHighlight(..) => "CouldNotHighlight",
        LogMessage::MissingCharacter(..) => "MissingCharacter",
        LogMessage::UnusualConversion(..) => "UnusualConversion",
        LogMessage::UnexpectedXmlElement(..) => "UnexpectedXmlElement",
        LogMessage::UnknownOrgExportOption(..) => "UnknownOrgExportOption",
        LogMessage::AtxHeadingInLhs(..) => "ATXHeadingInLHS",
        LogMessage::EnvironmentVariableUndefined(..) => "EnvironmentVariableUndefined",
        LogMessage::DuplicateAttribute(..) => "DuplicateAttribute",
        LogMessage::MakePdfInfo(..) => "MakePDFInfo",
        LogMessage::MakePdfWarning(..) => "MakePDFWarning",
        LogMessage::UnclosedDiv(..) => "UnclosedDiv",
        LogMessage::UnsupportedCodePage(..) => "UnsupportedCodePage",
    }
}

fn position(w: &mut JsonWriter, pos: &SourcePos) {
    w.field_str("source", &pos.source)
        .field_u64("line", u64::from(pos.line))
        .field_u64("column", u64::from(pos.column));
}

fn shown_ast<T: ToJson>(
    w: &mut JsonWriter,
    shown: &str,
    read: fn(&str, usize) -> Option<T>,
    max_depth: usize,
) {
    let Some(node) = read(shown, max_depth) else {
        w.field_str("contents", shown);
        return;
    };
    let json = json::value_to_json(&node);
    let depth = json::nesting_depth(&json) + 1;
    w.field("contents", |w| {
        if let Ok(tape) = json::parse_value(&json, depth) {
            w.aeson_value(tape.root());
        } else {
            w.raw(&json);
        }
    });
}

fn write_log_entry(w: &mut JsonWriter, message: &LogMessage, max_depth: usize) {
    use LogMessage::*;
    w.field_str("type", kind(message))
        .field_str("verbosity", message.level().label());

    // Pandoc puts contents, message, path, source, line and column first.
    // The remaining keys, including pretty, follow in code point order.
    match message {
        NotUtf8Encoded(source) => {
            w.field_str("source", source);
        }
        CouldNotDeduceFormat(extensions, format) => {
            w.field("extensions", |w| {
                w.array(|w| {
                    for item in extensions {
                        w.item_str(item);
                    }
                });
            })
            .field_str("format", format);
        }
        LoadedResource(original, found) => {
            w.field_str("for", original).field_str("from", found);
        }
        NoTitleElement(fallback) => {
            w.field_str("fallback", fallback);
        }
        NoLangSpecified | NoTranslation(_) | EnvironmentVariableUndefined(_) => {}
        InvalidLang(lang) => {
            w.field_str("lang", lang);
        }
        RunningFilter(path)
        | Fetching(path)
        | Extracting(path)
        | CouldNotDetermineMimeType(path) => {
            w.field_str("path", path);
        }
        FilterCompleted(path, ms) => {
            w.field_str("path", path)
                .field_str("milliseconds", &ms.to_string());
        }
        Deprecated(_, detail)
        | CiteprocWarning(detail)
        | CouldNotParseCss(detail)
        | CouldNotHighlight(detail)
        | MissingCharacter(detail)
        | UnusualConversion(detail)
        | MakePdfWarning(detail) => {
            w.field_str("message", detail);
        }
        CouldNotLoadTranslations(lang, detail) => {
            w.field_str("message", detail).field_str("lang", lang);
        }
        CouldNotFetchResource(path, detail)
        | CouldNotDetermineImageSize(path, detail)
        | CouldNotConvertImage(path, detail) => {
            w.field_str("message", detail).field_str("path", path);
        }
        NoteDefinedButNotUsed(key, pos) => {
            position(w, pos);
            w.field_str("key", key);
        }
        SkippedContent(contents, pos)
        | DuplicateLinkReference(contents, pos)
        | DuplicateNoteReference(contents, pos)
        | DuplicateIdentifier(contents, pos)
        | ReferenceNotFound(contents, pos)
        | CircularReference(contents, pos)
        | UndefinedToggle(contents, pos)
        | ParsingUnescaped(contents, pos) => {
            w.field_str("contents", contents);
            position(w, pos);
        }
        CouldNotLoadIncludeFile(path, pos) | CouldNotParseIncludeFile(path, pos) => {
            w.field_str("path", path);
            position(w, pos);
        }
        MacroAlreadyDefined(name, pos) => {
            position(w, pos);
            w.field_str("name", name);
        }
        ScriptingInfo(detail, pos) | ScriptingWarning(detail, pos) => {
            w.field_str("message", detail);
            if let Some(pos) = pos {
                position(w, pos);
            }
        }
        YamlWarning(pos, detail) => {
            w.field_str("message", detail);
            position(w, pos);
        }
        CouldNotConvertTexMath(input, detail) => {
            w.field_str("contents", input).field_str("message", detail);
        }
        IgnoredElement(text)
        | DocxParserWarning(text)
        | PowerpointTemplateWarning(text)
        | IgnoredIoError(text) => {
            w.field_str("contents", text);
        }
        InlineNotRendered(shown) => shown_ast(w, shown, weavon_native::read_inline, max_depth),
        BlockNotRendered(shown) => shown_ast(w, shown, weavon_native::read_block, max_depth),
        UnexpectedXmlElement(element, parent) => {
            w.field_str("element", element).field_str("parent", parent);
        }
        UnknownOrgExportOption(option) => {
            w.field_str("option", option);
        }
        AtxHeadingInLhs(level, text) => {
            w.field_str("contents", text).field_i64("level", *level);
        }
        DuplicateAttribute(attribute, _) => {
            w.field_str("attribute", attribute);
        }
        MakePdfInfo(description, detail) => {
            w.field_str("contents", detail)
                .field_str("description", description);
        }
        UnclosedDiv(open, close) => {
            for (key, pos) in [("closepos", close), ("openpos", open)] {
                w.field(key, |w| {
                    w.object(|w| position(w, pos));
                });
            }
        }
        UnsupportedCodePage(codepage) => {
            w.field_i64("codepage", *codepage);
        }
    }
    w.field_str("pretty", &message.text());
    match message {
        Deprecated(thing, _) => {
            w.field_str("thing", thing);
        }
        NoTranslation(term) => {
            w.field_str("term", term);
        }
        EnvironmentVariableUndefined(name) => {
            w.field_str("variable", name);
        }
        DuplicateAttribute(_, value) => {
            w.field_str("value", value);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log_json(messages: &[LogMessage]) -> serde_json::Value {
        let mut writer = JsonWriter::new();
        write_log_array(&mut writer, messages, 64);
        serde_json::from_str(&writer.into_string()).unwrap_or_default()
    }

    #[test]
    fn pretty_precedes_value_in_a_duplicate_attribute_log() {
        let message = LogMessage::DuplicateAttribute("key".into(), "val".into());
        let mut writer = JsonWriter::new();
        write_log_array(&mut writer, &[message], 64);
        let text = writer.as_str();
        assert!(text.contains(r#""attribute":"key","pretty":"#), "{text}");
        assert!(text.ends_with(r#"","value":"val"}]"#), "{text}");
    }

    #[test]
    fn writes_the_fields_of_each_message_kind() {
        assert_eq!(log_json(&[]), serde_json::json!([]));
        let log = log_json(&[
            LogMessage::DuplicateLinkReference("[x]".into(), SourcePos::new("", 2, 1)),
            LogMessage::CouldNotConvertTexMath("\\bad{".into(), "unexpected EOF".into()),
            LogMessage::NoTitleElement("-".into()),
            LogMessage::InlineNotRendered("RawInline (Format \"tex\") \"\\\\foo\"".into()),
            LogMessage::BlockNotRendered("RawBlock (Format \"html\") \"<div>...".into()),
        ]);
        assert_eq!(
            log[0],
            serde_json::json!({
                "type": "DuplicateLinkReference",
                "verbosity": "WARNING",
                "contents": "[x]",
                "source": "",
                "line": 2,
                "column": 1,
                "pretty": "Duplicate link reference '[x]' at line 2 column 1",
            })
        );
        assert_eq!(log[1]["contents"], "\\bad{");
        assert_eq!(log[1]["message"], "unexpected EOF");
        assert_eq!(log[2]["verbosity"], "INFO");
        assert_eq!(log[2]["fallback"], "-");
        assert_eq!(
            log[3]["contents"],
            serde_json::json!({ "t": "RawInline", "c": ["tex", "\\foo"] })
        );
        assert_eq!(log[4]["contents"], "RawBlock (Format \"html\") \"<div>...");
    }
}
