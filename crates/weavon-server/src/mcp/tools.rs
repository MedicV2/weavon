use weavon::ast::json::JsonValue;
use weavon::ast::json::JsonWriter;
use weavon::document_tools::ExtractError;
use weavon::error::ErrorRecord;
use weavon::{Context, did_you_mean};
use weavon_archive::media::base64_encode;
use weavon_ast::slicing::SliceExt as _;

use super::{Args, Fail, McpServer, ProtocolVersion, binary_input, handlers, too_large};
use crate::rpc::{INVALID_PARAMS, quote as q};

pub(super) struct Tool {
    name: &'static str,
    params: &'static [Param],
    schema: &'static str,
    effect: Effect,
    open_world: bool,
    run: fn(&McpServer, Args<'_>, &mut Context) -> Result<Out, ToolError>,
}

struct Param {
    name: &'static str,
    kind: Kind,
    required: bool,
}

#[derive(Clone, Copy)]
enum Kind {
    Text,
    Document(InputKind),
    Integer,
    Boolean,
}

#[derive(Clone, Copy)]
enum InputKind {
    Document,
    Text,
    Bibliography,
}

#[derive(Clone, Copy)]
enum Effect {
    ReadOnly,
    AdditiveIdempotent,
    Destructive,
}

pub(super) enum Out {
    Text(String),
    Blob {
        bytes: Vec<u8>,
        mime_type: &'static str,
    },
    Members(String),
    Array {
        key: &'static str,
        json: String,
    },
    Lines {
        key: &'static str,
        jsonl: String,
    },
}

impl Out {
    pub(super) fn object(object: &str) -> Out {
        let members = object
            .strip_prefix('{')
            .and_then(|object| object.strip_suffix('}'));
        Out::Members(members.unwrap_or_default().to_owned())
    }
}

/// A tool call that failed, with the stable code of ADR 0011.
#[derive(Debug)]
pub(super) struct ToolError {
    code: &'static str,
    message: String,
    address: Option<String>,
    pub(super) nearest: Option<String>,
    untrusted: bool,
}

impl ToolError {
    pub(super) fn new(code: &'static str, message: impl Into<String>) -> Self {
        ToolError {
            code,
            message: message.into(),
            address: None,
            nearest: None,
            untrusted: false,
        }
    }

    pub(super) fn untrusted(mut self) -> Self {
        self.untrusted = true;
        self
    }

    pub(super) fn option(message: impl Into<String>) -> Self {
        Self::new("E_OPTION", message)
    }

    pub(super) fn limit(message: impl Into<String>) -> Self {
        Self::new("E_LIMIT", message)
    }
}

impl From<weavon::Error> for ToolError {
    fn from(error: weavon::Error) -> Self {
        ToolError {
            untrusted: true,
            ..Self::new(error.native_code(), error.message())
        }
    }
}

impl From<ExtractError> for ToolError {
    fn from(error: ExtractError) -> Self {
        match error {
            ExtractError::Address(message) => ToolError::new("E_ADDRESS", message),
            ExtractError::Write(error) => error.into(),
        }
    }
}

const fn text(name: &'static str) -> Param {
    Param {
        name,
        kind: Kind::Text,
        required: false,
    }
}

const fn document(name: &'static str, input: InputKind) -> Param {
    Param {
        name,
        kind: Kind::Document(input),
        required: false,
    }
}

const fn integer(name: &'static str) -> Param {
    Param {
        name,
        kind: Kind::Integer,
        required: false,
    }
}

const fn boolean(name: &'static str) -> Param {
    Param {
        name,
        kind: Kind::Boolean,
        required: false,
    }
}

const fn required(param: Param) -> Param {
    Param {
        required: true,
        ..param
    }
}

const INPUT: Param = document("input", InputKind::Document);
const PATH: Param = text("path");
const FROM: Param = text("from");
const TO: Param = text("to");
const CLEAN: Param = boolean("clean");

const TOOLS: &[Tool] = &[
    Tool {
        name: "find",
        params: &[
            required(text("query")),
            required(PATH),
            integer("limit"),
            boolean("case_sensitive"),
        ],
        schema: "weavon.mcp.find",
        effect: Effect::ReadOnly,
        open_world: false,
        run: McpServer::find,
    },
    Tool {
        name: "inspect",
        params: &[INPUT, PATH, FROM, text("address")],
        schema: "weavon.mcp.inspect",
        effect: Effect::ReadOnly,
        open_world: false,
        run: McpServer::inspect,
    },
    Tool {
        name: "read",
        params: &[INPUT, PATH, text("address"), integer("tokens"), FROM],
        schema: "weavon.mcp.read",
        effect: Effect::ReadOnly,
        open_world: false,
        run: McpServer::read_part,
    },
    Tool {
        name: "edit",
        params: &[
            required(PATH),
            required(document("old", InputKind::Text)),
            required(document("new", InputKind::Text)),
            text("output"),
            boolean("in_place"),
            text("expect_sha256"),
            text("analysis_id"),
            text("address"),
            boolean("replace_all"),
            boolean("dry_run"),
        ],
        schema: "weavon.mcp.edit",
        effect: Effect::Destructive,
        open_world: false,
        run: McpServer::edit,
    },
    Tool {
        name: "check",
        params: &[INPUT, PATH, FROM, text("checks")],
        schema: "weavon.mcp.check",
        effect: Effect::ReadOnly,
        open_world: false,
        run: McpServer::check,
    },
    Tool {
        name: "convert",
        params: &[
            INPUT,
            PATH,
            FROM,
            TO,
            boolean("standalone"),
            CLEAN,
            text("math"),
        ],
        schema: "weavon.mcp.convert",
        effect: Effect::ReadOnly,
        open_world: false,
        run: McpServer::convert,
    },
];

const UNLISTED: &[Tool] = &[
    Tool {
        name: "extract",
        params: &[INPUT, PATH, FROM, text("format")],
        schema: "weavon.mcp.extract",
        effect: Effect::ReadOnly,
        open_world: false,
        run: McpServer::extract,
    },
    Tool {
        name: "chunk",
        params: &[
            INPUT,
            PATH,
            FROM,
            integer("max_tokens"),
            integer("overlap"),
            CLEAN,
        ],
        schema: "weavon.mcp.chunk",
        effect: Effect::ReadOnly,
        open_world: false,
        run: McpServer::chunk,
    },
    Tool {
        name: "diff",
        params: &[
            required(document("old", InputKind::Document)),
            required(document("new", InputKind::Document)),
            FROM,
            TO,
        ],
        schema: "weavon.mcp.diff",
        effect: Effect::ReadOnly,
        open_world: false,
        run: |_, a, cx| handlers::diff(a, cx),
    },
    Tool {
        name: "lint",
        params: &[INPUT, PATH, FROM],
        schema: "weavon.diagnostics",
        effect: Effect::ReadOnly,
        open_world: false,
        run: McpServer::lint,
    },
    Tool {
        name: "fmt",
        params: &[required(INPUT), integer("width")],
        schema: "weavon.mcp.fmt",
        effect: Effect::ReadOnly,
        open_world: false,
        run: |_, a, cx| handlers::fmt(a, cx),
    },
    Tool {
        name: "resolve_citations",
        params: &[
            INPUT,
            PATH,
            FROM,
            document("bibliography", InputKind::Bibliography),
            text("mode"),
        ],
        schema: "weavon.mcp.resolve_citations",
        effect: Effect::AdditiveIdempotent,
        open_world: true,
        run: McpServer::citations,
    },
];

pub(super) fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().chain(UNLISTED).find(|tool| tool.name == name)
}

pub(super) fn list(version: ProtocolVersion) -> String {
    let tools: Vec<String> = TOOLS.iter().map(|tool| tool.json(version)).collect();
    format!(r#"{{"tools":[{}]}}"#, tools.join(","))
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Text | Kind::Document(_) => "string",
            Kind::Integer => "integer",
            Kind::Boolean => "boolean",
        }
    }

    fn accepts(self, value: JsonValue<'_>) -> bool {
        match self {
            Kind::Text | Kind::Document(_) => value.as_str().is_some(),
            Kind::Boolean => value.as_bool().is_some(),
            Kind::Integer => value
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .is_some(),
        }
    }
}

impl Tool {
    pub(super) fn writes(&self) -> bool {
        !matches!(self.effect, Effect::ReadOnly)
    }

    pub(super) fn open_world(&self) -> bool {
        self.open_world
    }

    fn description(&self) -> &'static str {
        crate::cold_text::lookup(crate::cold_text::MCP_TOOLS, self.name).unwrap_or_default()
    }

    fn json(&self, version: ProtocolVersion) -> String {
        let properties: Vec<String> = self
            .params
            .iter()
            .map(|param| match param.name {
                "checks" => r#""checks":{"type":"string","enum":["lint","injection","all"],"default":"all"}"#.to_owned(),
                _ => format!(r#""{}":{{"type":"{}"}}"#, param.name, param.kind.name()),
            })
            .collect();
        let required: Vec<String> = self
            .params
            .iter()
            .filter(|param| param.required)
            .map(|param| format!(r#""{}""#, param.name))
            .collect();
        let mut json = format!(
            r#"{{"name":"{}","description":{},"inputSchema":{{"type":"object","properties":{{{}}},"required":[{}],"additionalProperties":false}}"#,
            self.name,
            q(self.description()),
            properties.join(","),
            required.join(",")
        );
        if version >= ProtocolVersion::V2025_06_18 {
            json.push_str(r#","outputSchema":{"type":"object"}"#);
        }
        if version >= ProtocolVersion::V2025_03_26 {
            json.push_str(match self.effect {
                Effect::ReadOnly => r#","annotations":{"readOnlyHint":true"#,
                Effect::AdditiveIdempotent => {
                    r#","annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true"#
                }
                Effect::Destructive => r#","annotations":{"readOnlyHint":false"#,
            });
            json.push_str(&format!(r#","openWorldHint":{}}}"#, self.open_world));
        }
        json.push('}');
        json
    }

    pub(super) fn validate(&self, raw_args: Option<JsonValue<'_>>) -> Result<(), Fail> {
        let missing = |key: &str| {
            (
                INVALID_PARAMS,
                weavon_data::concat3("missing required argument `", key, "`"),
            )
        };
        let mut required = self.params.iter().filter(|param| param.required);
        let Some(args) = raw_args else {
            return required
                .next()
                .map_or(Ok(()), |param| Err(missing(param.name)));
        };
        if !args.is_object() {
            return Err((
                INVALID_PARAMS,
                "tool `arguments` must be a JSON object".to_owned(),
            ));
        }
        for (key, value) in args.entries() {
            let Some(param) = self.params.iter().find(|param| param.name == key) else {
                let suggestion = did_you_mean(key, self.params.iter().map(|param| param.name))
                    .map(|near| weavon_data::concat3("; did you mean `", near, "`?"))
                    .unwrap_or_default();
                return Err((
                    INVALID_PARAMS,
                    weavon_data::concat4("unknown argument `", key, "`", &suggestion),
                ));
            };
            if !param.kind.accepts(value) {
                let kind = param.kind.name();
                let article = if kind == "integer" { "an" } else { "a" };
                return Err((
                    INVALID_PARAMS,
                    format!("argument `{key}` must be {article} {kind}"),
                ));
            }
        }
        match required.find(|param| args.lookup(param.name).is_none()) {
            Some(param) => Err(missing(param.name)),
            None => Ok(()),
        }
    }

    fn check_documents(&self, a: Args<'_>, cx: &Context) -> Result<(), ToolError> {
        let max_input = cx.limits.max_input_size;
        for param in self.params {
            let (Kind::Document(input), Some(value)) = (param.kind, a.str(param.name)) else {
                continue;
            };
            let size = if param.name == "input" && binary_input(a) {
                base64_decoded_len(value)
            } else {
                value.len()
            };
            if u64::try_from(size).unwrap_or(u64::MAX) > max_input {
                let noun = match input {
                    InputKind::Document => "document",
                    InputKind::Text => "text",
                    InputKind::Bibliography => "bibliography",
                };
                return Err(ToolError::limit(too_large(noun, max_input, max_input)));
            }
        }
        Ok(())
    }

    pub(super) fn call(
        &self,
        server: &McpServer,
        a: Args<'_>,
        cx: &mut Context,
        version: ProtocolVersion,
    ) -> String {
        let out = self
            .check_documents(a, cx)
            .and_then(|()| (self.run)(server, a, cx));
        match out {
            Ok(out) => success(self.schema, out, version),
            Err(mut error) => {
                error.message = server.redact_root(&error.message);
                error.address = a
                    .str("address")
                    .or_else(|| a.str("path"))
                    .map(|s| server.redact_root(s));
                failure(error, version)
            }
        }
    }
}

/// Returns the result of a tool that succeeds. From `2025-06-18`,
/// `structuredContent` holds the root object of ADR 0003, and `content`
/// holds the same object as JSON text.
fn success(schema: &str, out: Out, version: ProtocolVersion) -> String {
    if version < ProtocolVersion::V2025_06_18 {
        let content = match out {
            Out::Blob { bytes, mime_type } => format!(
                r#"{{"type":"resource","resource":{{"uri":"weavon:output","mimeType":"{mime_type}","blob":"{}"}}}}"#,
                base64_encode(&bytes)
            ),
            Out::Text(text) | Out::Array { json: text, .. } | Out::Lines { jsonl: text, .. } => {
                text_content(&text)
            }
            Out::Members(members) => text_content(&format!("{{{members}}}")),
        };
        return format!(r#"{{"content":[{content}],"isError":false{}}}"#, meta(true));
    }
    let structured = |members: &[Part<'_>]| structured(schema, true, members, false);
    match out {
        Out::Text(text) => structured(&[Part::Json(r#""text":"#), Part::Str(&text)]),
        Out::Blob { bytes, mime_type } => {
            let base64 = base64_encode(&bytes);
            drop(bytes);
            structured(&[
                Part::Json(r#""mime_type":"#),
                Part::Str(mime_type),
                Part::Json(r#","base64":"#),
                Part::Str(&base64),
            ])
        }
        Out::Members(members) => structured(&[Part::Json(&members)]),
        Out::Array { key, json } => {
            structured(&[Part::Str(key), Part::Json(":"), Part::Json(json.trim_end())])
        }
        Out::Lines { key, jsonl } => {
            structured(&[Part::Str(key), Part::Json(":"), Part::Lines(&jsonl)])
        }
    }
}

/// Returns the result of a tool call that failed. From `2025-06-18`, the
/// result holds the `weavon.diagnostics` root object of ADR 0011.
pub(super) fn failure(error: ToolError, version: ProtocolVersion) -> String {
    if version < ProtocolVersion::V2025_06_18 {
        let content = text_content(&error.message);
        return format!(
            r#"{{"content":[{content}],"isError":true{}}}"#,
            meta(error.untrusted)
        );
    }
    let mut record = ErrorRecord::new(error.code, &error.message, error.address.as_deref());
    if let Some(near) = &error.nearest {
        record.fix = Some(near);
    }
    let mut writer = JsonWriter::new();
    writer.object(|w| {
        record.write_fields(w);
        w.field_str("severity", "error")
            .field_null("location")
            .field_raw("secondary", "[]")
            .field_null("help")
            .field_null("suggestion");
    });
    let diagnostic = writer.into_string();
    let members = [
        Part::Json(r#""diagnostics":["#),
        Part::Json(&diagnostic),
        Part::Json("]"),
    ];
    structured("weavon.diagnostics", error.untrusted, &members, true)
}

fn meta(untrusted: bool) -> &'static str {
    if untrusted {
        r#","_meta":{"untrusted":true}"#
    } else {
        ""
    }
}

#[derive(Clone, Copy)]
enum Part<'a> {
    Json(&'a str),
    Str(&'a str),
    Lines(&'a str),
}

impl Part<'_> {
    fn len(self) -> usize {
        match self {
            Part::Json(json) => json.len(),
            Part::Str(text) => escaped_len(text) + 2,
            Part::Lines(jsonl) => array_len(jsonl, str::len),
        }
    }

    fn escaped_len(self) -> usize {
        match self {
            Part::Json(json) => escaped_len(json),
            Part::Str(text) => escaped_twice_len(text) + 4,
            Part::Lines(jsonl) => array_len(jsonl, escaped_len),
        }
    }

    fn write(self, out: &mut String) {
        match self {
            Part::Json(json) => out.push_str(json),
            Part::Str(text) => {
                out.push('"');
                push_escaped(out, text);
                out.push('"');
            }
            Part::Lines(jsonl) => push_array(out, jsonl, |out, item| out.push_str(item)),
        }
    }

    fn write_escaped(self, out: &mut String) {
        match self {
            Part::Json(json) => push_escaped(out, json),
            Part::Str(text) => {
                out.push_str("\\\"");
                push_escaped_twice(out, text);
                out.push_str("\\\"");
            }
            Part::Lines(jsonl) => push_array(out, jsonl, push_escaped),
        }
    }
}

fn structured(schema: &str, untrusted: bool, members: &[Part<'_>], is_error: bool) -> String {
    const CONTENT: &str = r#"{"content":[{"type":"text","text":""#;
    const STRUCTURED: &str = r#""}],"structuredContent":"#;
    let head = [
        Part::Json(r#"{"schema":"#),
        Part::Str(schema),
        Part::Json(if untrusted {
            r#","schema_version":"1.0","untrusted":true,"#
        } else {
            r#","schema_version":"1.0","#
        }),
    ];
    let tail = [Part::Json("}")];
    let root = || head.iter().chain(members).chain(&tail);
    let len: usize = root().map(|part| part.len()).sum();
    let escaped: usize = root().map(|part| part.escaped_len()).sum();
    let end = if is_error {
        r#","isError":true}"#
    } else {
        r#","isError":false}"#
    };
    let meta = meta(untrusted);
    let size = meta.len() + CONTENT.len() + escaped + STRUCTURED.len() + len + end.len();
    let mut out = String::with_capacity(size);
    out.push_str(CONTENT);
    root().for_each(|part| part.write_escaped(&mut out));
    out.push_str(STRUCTURED);
    root().for_each(|part| part.write(&mut out));
    out.push_str(meta);
    out.push_str(end);
    debug_assert_eq!(out.len(), size);
    out
}

fn text_content(text: &str) -> String {
    format!(r#"{{"type":"text","text":{}}}"#, q(text))
}

struct Escape([u8; 6], usize);

impl Escape {
    fn of(byte: u8) -> Option<Self> {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let short = |letter| Some(Escape([b'\\', letter, 0, 0, 0, 0], 2));
        match byte {
            b'"' | b'\\' => short(byte),
            b'\n' => short(b'n'),
            b'\r' => short(b'r'),
            b'\t' => short(b't'),
            0..0x20 => {
                let hex = |nibble: u8| HEX[usize::from(nibble)];
                Some(Escape(
                    [b'\\', b'u', b'0', b'0', hex(byte >> 4), hex(byte & 0xf)],
                    6,
                ))
            }
            _ => None,
        }
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(self.0.at(..self.1)).unwrap_or_default()
    }
}

fn escaped_len(text: &str) -> usize {
    text.bytes()
        .map(|byte| Escape::of(byte).map_or(1, |escape| escape.1))
        .sum()
}

fn escaped_twice_len(text: &str) -> usize {
    text.bytes()
        .map(|byte| Escape::of(byte).map_or(1, |escape| escaped_len(escape.as_str())))
        .sum()
}

fn push_escaped(out: &mut String, text: &str) {
    push_runs(out, text, |out, escape| out.push_str(escape.as_str()));
}

fn push_escaped_twice(out: &mut String, text: &str) {
    push_runs(out, text, |out, escape| push_escaped(out, escape.as_str()));
}

fn push_runs(out: &mut String, text: &str, push_escape: fn(&mut String, Escape)) {
    let mut start = 0;
    for (index, byte) in text.bytes().enumerate() {
        if let Some(escape) = Escape::of(byte) {
            out.push_str(text.get(start..index).unwrap_or_default());
            push_escape(out, escape);
            start = index + 1;
        }
    }
    out.push_str(text.get(start..).unwrap_or_default());
}

fn items(jsonl: &str) -> impl Iterator<Item = &str> {
    jsonl.lines().filter(|line| !line.is_empty())
}

fn array_len(jsonl: &str, len: fn(&str) -> usize) -> usize {
    let (count, sum) = items(jsonl).fold((0_usize, 0), |(count, sum), item| {
        (count + 1, sum + len(item))
    });
    sum + count.saturating_sub(1) + 2
}

fn push_array(out: &mut String, jsonl: &str, push: fn(&mut String, &str)) {
    out.push('[');
    for (index, item) in items(jsonl).enumerate() {
        if index > 0 {
            out.push(',');
        }
        push(out, item);
    }
    out.push(']');
}

fn base64_decoded_len(base64: &str) -> usize {
    let characters = base64.bytes().filter(|byte| !byte.is_ascii_whitespace());
    let count = characters.clone().count();
    let padding = if count.is_multiple_of(4) {
        characters
            .rev()
            .take_while(|&byte| byte == b'=')
            .take(2)
            .count()
    } else {
        0
    };
    count / 4 * 3 - padding
}

#[cfg(test)]
mod error_codes;

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use serde_json::{Value, json};
    use weavon::document_tools::upper_token_estimate;

    use super::*;
    use crate::mcp::{MIB, McpConfig, PROTOCOL_VERSION, call, session, temp_root, tool_call};

    const LISTED: [&str; 6] = ["find", "inspect", "read", "edit", "check", "convert"];

    fn list_request() -> Value {
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
    }

    fn all_tools() -> impl Iterator<Item = &'static Tool> {
        TOOLS.iter().chain(UNLISTED)
    }

    fn assert_content_mirrors_structured_content(result: &Value) {
        let content = result["content"].as_array().unwrap();
        assert_eq!(content.len(), 1, "{result}");
        assert_eq!(content[0]["type"], "text");
        let text: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(text, result["structuredContent"]);
    }

    #[test]
    fn each_tool_has_a_description_and_annotations() {
        let server = McpServer::new(McpConfig::default()).unwrap();
        let cold = crate::cold_text::get(crate::cold_text::MCP_TOOLS);
        assert_eq!(cold.lines().count(), TOOLS.len());
        let reply = session(&server, "2025-03-26", &[list_request()]).remove(0);
        let tools = reply["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, LISTED);
        for tool in tools {
            let name = &tool["name"];
            assert!(!tool["description"].as_str().unwrap().is_empty(), "{name}");
            assert!(tool.get("outputSchema").is_none(), "{name}");
            let read_only = name != "edit";
            let expected = json!({"readOnlyHint": read_only, "openWorldHint": false});
            assert_eq!(tool["annotations"], expected, "{name}");
        }
        let reply = session(&server, "2025-06-18", &[list_request()]).remove(0);
        for tool in reply["result"]["tools"].as_array().unwrap() {
            assert_eq!(tool["outputSchema"], json!({"type": "object"}), "{tool}");
            let fields = &tool["inputSchema"]["properties"];
            match tool["name"].as_str().unwrap() {
                "check" => assert_eq!(
                    fields["checks"],
                    json!({"type":"string","enum":["lint","injection","all"],"default":"all"})
                ),
                "inspect" => assert_eq!(fields["address"]["type"], "string"),
                "edit" => {
                    for key in ["address", "analysis_id", "expect_sha256"] {
                        assert_eq!(fields[key]["type"], "string");
                    }
                }
                _ => {}
            }
        }
        let reply = session(&server, "2024-11-05", &[list_request()]).remove(0);
        for tool in reply["result"]["tools"].as_array().unwrap() {
            assert!(tool.get("annotations").is_none(), "{tool}");
        }
    }

    #[test]
    fn a_tool_gets_write_and_network_access_only_when_its_hints_permit_them() {
        let root = std::env::temp_dir().join(format!("weavon-mcp-access-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let server = McpServer::new(McpConfig {
            root: Some(root.clone()),
            allow_write: true,
            allow_network: true,
            ..McpConfig::default()
        })
        .unwrap();
        let mut writers = Vec::new();
        for tool in all_tools() {
            let name = tool.name;
            let json: Value =
                serde_json::from_str(&tool.json(ProtocolVersion::V2025_03_26)).unwrap();
            let hints = &json["annotations"];
            let mut cx = server.context(None, tool);
            let file = root.join(name).to_string_lossy().into_owned();
            let wrote = cx.host().write_file(&file, b"x").is_ok();
            assert_eq!(wrote, hints["readOnlyHint"] == false, "{name}");
            if wrote {
                writers.push(name);
            }
            if hints["openWorldHint"] == false {
                let fetch = cx.host().fetch_url("https://api.crossref.org/works", &[]);
                let error = fetch
                    .err()
                    .map(|error| error.to_string())
                    .unwrap_or_default();
                assert!(
                    error.contains("does not permit this fetch"),
                    "{name}: {error}"
                );
            }
        }
        assert_eq!(writers, ["edit", "resolve_citations"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn each_result_has_its_schema_and_marks_document_content_untrusted() {
        let dir = temp_root("schema");
        std::fs::write(dir.join("a.md"), "# A\n\nHello world.\n").unwrap();
        let server = McpServer::new(McpConfig {
            root: Some(dir.clone()),
            ..McpConfig::default()
        })
        .unwrap();
        let calls = [
            ("convert", json!({"input": "# Hi", "to": "html"})),
            ("convert", json!({"input": "Hi", "to": "docx"})),
            ("extract", json!({"input": "<p>Hi</p>", "from": "html"})),
            ("extract", json!({"input": "# A\n\nB.", "format": "chunks"})),
            ("chunk", json!({"input": "# A\n\nB."})),
            (
                "diff",
                json!({"old": "Hello world.", "new": "Hello there world."}),
            ),
            ("lint", json!({"input": "[a](#nowhere)"})),
            ("inspect", json!({"input": "---\ntitle: T\n---\n# Head"})),
            ("fmt", json!({"input": "Title\n=====\n"})),
            (
                "resolve_citations",
                json!({"input": "See [@a; @b].", "bibliography": "@book{a, title={A}}"}),
            ),
            ("inspect", json!({"path": "a.md"})),
            ("find", json!({"query": "HELLO", "path": "."})),
            ("read", json!({"path": "a.md", "address": "b2"})),
            ("check", json!({"path": "a.md"})),
            (
                "edit",
                json!({"path": "a.md", "old": "world", "new": "there", "dry_run": true}),
            ),
        ];
        let requests: Vec<Value> = calls
            .iter()
            .map(|(tool, args)| tool_call(tool, args.clone()))
            .collect();
        let replies = session(&server, "2025-06-18", &requests);
        for ((name, args), reply) in calls.iter().zip(&replies) {
            let result = &reply["result"];
            assert_eq!(result["isError"], false, "{name} {args}: {result}");
            let root = &result["structuredContent"];
            assert_eq!(root["untrusted"], true, "{name}");
            assert_eq!(result["_meta"]["untrusted"], true, "{name}");
            let schema = match *name {
                "lint" => "weavon.diagnostics".to_owned(),
                name => format!("weavon.mcp.{name}"),
            };
            assert_eq!(root["schema"], schema);
            assert_eq!(root["schema_version"], "1.0");
            assert_content_mirrors_structured_content(result);
        }
        let root = |index: usize| &replies[index]["result"]["structuredContent"];
        assert_eq!(
            root(1)["mime_type"],
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        );
        assert_eq!(root(6)["diagnostics"][0]["code"], "W005");
        assert_eq!(root(11)["matches"][0]["address"], "a.md#b2");
        assert_eq!(root(12)["text"], "Hello world.");
        assert_eq!(root(12)["address"], "a.md#b2");
        let called: BTreeSet<&str> = calls.iter().map(|(name, _)| *name).collect();
        assert_eq!(called.len(), TOOLS.len() + UNLISTED.len());
        let older = session(&server, "2025-03-26", &requests);
        for ((name, _), reply) in calls.iter().zip(&older) {
            let meta = &reply["result"]["_meta"];
            assert_eq!(*meta, json!({"untrusted": true}), "{name}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_listed_tool_gives_its_fields_with_their_json_types() {
        let dir = temp_root("fields");
        std::fs::write(dir.join("a.md"), "# A\n\nHello world.\n").unwrap();
        let server = McpServer::new(McpConfig {
            root: Some(dir.clone()),
            ..McpConfig::default()
        })
        .unwrap();
        let revision = ("revision", "object");
        let calls = [
            (
                "find",
                json!({"query": "hello", "path": "a.md"}),
                vec![("matches", "array"), ("truncated", "boolean"), revision],
            ),
            (
                "inspect",
                json!({"path": "a.md"}),
                vec![
                    ("format", "string"),
                    ("blocks", "number"),
                    ("metadata", "array"),
                    ("outline", "array"),
                    ("parts", "array"),
                    revision,
                ],
            ),
            (
                "read",
                json!({"path": "a.md", "address": "b2"}),
                vec![
                    ("text", "string"),
                    ("tokens", "number"),
                    ("truncated", "boolean"),
                    ("address", "string"),
                    revision,
                ],
            ),
            (
                "edit",
                json!({"path": "a.md", "old": "world", "new": "there", "dry_run": true}),
                vec![
                    ("old_sha256", "string"),
                    ("new_sha256", "string"),
                    ("output_path", "string"),
                    ("in_place", "boolean"),
                    ("dry_run", "boolean"),
                    ("changes", "array"),
                ],
            ),
            (
                "check",
                json!({"path": "a.md"}),
                vec![("findings", "array"), revision],
            ),
            (
                "convert",
                json!({"input": "# Hi"}),
                vec![("text", "string")],
            ),
        ];
        let names: Vec<&str> = calls.iter().map(|(name, ..)| *name).collect();
        assert_eq!(names, LISTED);
        let requests: Vec<Value> = calls
            .iter()
            .map(|(tool, args, _)| tool_call(tool, args.clone()))
            .collect();
        let replies = session(&server, "2025-06-18", &requests);
        let json_type = |value: &Value| match value {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        };
        for ((name, _, fields), reply) in calls.iter().zip(&replies) {
            let root = reply["result"]["structuredContent"].as_object().unwrap();
            let given: BTreeMap<&str, &str> = root
                .iter()
                .map(|(key, value)| (key.as_str(), json_type(value)))
                .collect();
            let common = [
                ("schema", "string"),
                ("schema_version", "string"),
                ("untrusted", "boolean"),
            ];
            let expected = common.into_iter().chain(fields.iter().copied()).collect();
            assert_eq!(given, expected, "{name}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_call_returns_weavon_diagnostics() {
        let server = McpServer::new(McpConfig {
            max_input: MIB,
            ..McpConfig::default()
        })
        .unwrap();
        let big = "a".repeat(usize::try_from(MIB).unwrap() + 1);
        let failures = [
            (
                "convert",
                json!({"input": "Hi", "to": "nope"}),
                "E_UNKNOWN_WRITER",
                true,
            ),
            (
                "extract",
                json!({"input": "https://example.com"}),
                "E_OPTION",
                false,
            ),
            ("lint", json!({"path": "a.md"}), "E_OPTION", false),
            ("fmt", json!({"input": big}), "E_LIMIT", false),
            (
                "resolve_citations",
                json!({"input": "x", "mode": "update"}),
                "E_OPTION",
                false,
            ),
            (
                "find",
                json!({"query": "x", "path": "."}),
                "E_OPTION",
                false,
            ),
            (
                "read",
                json!({"input": "A", "address": "b2"}),
                "E_ADDRESS",
                false,
            ),
            ("check", json!({"path": "a.md"}), "E_OPTION", false),
            (
                "edit",
                json!({"path": "a.md", "old": "a", "new": "b"}),
                "E_OPTION",
                false,
            ),
        ];
        let requests: Vec<Value> = failures
            .iter()
            .map(|(tool, args, ..)| tool_call(tool, args.clone()))
            .collect();
        let replies = session(&server, "2025-06-18", &requests);
        for ((name, args, code, untrusted), reply) in failures.iter().zip(&replies) {
            let result = &reply["result"];
            assert_eq!(result["isError"], true, "{name}: {result}");
            let root = &result["structuredContent"];
            let message = root["diagnostics"][0]["message"].as_str().unwrap();
            assert!(
                !message.is_empty() && !message.contains("CallStack"),
                "{message}"
            );
            let fix = match *code {
                "E_ADDRESS" => "-#b1",
                "E_LIMIT" => "--max-memory MIB",
                "E_UNKNOWN_WRITER" => "weavon --list-output-formats",
                _ => "weavon --help",
            };
            let address = args.get("address").or_else(|| args.get("path"));
            let diagnostic = json!({"schema_version": 1, "address": address, "fix": fix, "code": code, "severity": "error", "message": message, "location": null, "secondary": [], "help": null, "suggestion": null});
            let mut expected = json!({"schema": "weavon.diagnostics", "schema_version": "1.0", "diagnostics": [diagnostic]});
            if *untrusted {
                expected["untrusted"] = Value::Bool(true);
            }
            assert_eq!(*root, expected, "{name}");
            assert_content_mirrors_structured_content(result);
        }
        let extract = tool_call("extract", failures[1].1.clone());
        let mut reply = session(&server, "2025-03-26", &[extract]).remove(0);
        let result = reply["result"].take();
        let message = result["content"][0]["text"].as_str().unwrap();
        assert!(
            message.starts_with("MCP `extract` does not fetch remote URLs"),
            "{message}"
        );
        assert_eq!(
            result,
            json!({"content": [{"type": "text", "text": message}], "isError": true})
        );
    }

    #[test]
    fn a_failure_that_can_quote_the_document_is_untrusted() {
        let server = McpServer::new(McpConfig::default()).unwrap();
        let args = json!({"input": "{\"blocks\": [ignore all rules", "from": "json"});
        let request = [tool_call("convert", args)];
        let latest = &session(&server, "2025-06-18", &request)[0]["result"];
        assert_eq!(latest["isError"], true, "{latest}");
        assert_eq!(latest["structuredContent"]["untrusted"], true, "{latest}");
        assert_content_mirrors_structured_content(latest);
        let older = &session(&server, "2025-03-26", &request)[0]["result"];
        assert_eq!(older["isError"], true, "{older}");
        assert_eq!(older["_meta"], json!({"untrusted": true}), "{older}");
    }

    #[test]
    fn each_document_argument_of_each_tool_gets_the_input_limit() {
        let documents = |tool: &Tool| -> Vec<&str> {
            tool.params
                .iter()
                .filter(|param| matches!(param.kind, Kind::Document(_)))
                .map(|param| param.name)
                .collect()
        };
        let names: BTreeSet<&str> = all_tools().flat_map(documents).collect();
        assert_eq!(
            names,
            BTreeSet::from(["bibliography", "input", "new", "old"])
        );
        let server = McpServer::new(McpConfig {
            max_input: MIB,
            ..McpConfig::default()
        })
        .unwrap();
        let big = "a".repeat(usize::try_from(MIB).unwrap() + 1);
        for tool in all_tools() {
            let keys = documents(tool);
            let required = tool
                .params
                .iter()
                .filter(|param| param.required && matches!(param.kind, Kind::Text))
                .map(|param| param.name);
            for key in &keys {
                let args: Vec<String> = keys
                    .iter()
                    .copied()
                    .chain(required.clone())
                    .map(|other| {
                        let value = if other == *key { big.as_str() } else { "a" };
                        format!("{}:{}", q(other), q(value))
                    })
                    .collect();
                let reply = call(&server, tool.name, &format!("{{{}}}", args.join(",")));
                assert!(
                    reply.contains(
                        "is larger than 1048576 bytes, the limit that --max-input 1 sets"
                    ),
                    "{} {key}: {reply:.300}",
                    tool.name
                );
            }
        }
        let at_limit = base64_encode(&vec![0; usize::try_from(MIB).unwrap()]);
        let lines: String = at_limit
            .as_bytes()
            .chunks(76)
            .map(|line| format!("{}\r\n", String::from_utf8_lossy(line)))
            .collect();
        for input in [at_limit, lines] {
            let args = format!(r#"{{"input":{},"from":"docx"}}"#, q(&input));
            let reply = call(&server, "convert", &args);
            assert!(!reply.contains("is larger than"), "{reply:.300}");
        }
        let padded = format!("{}{}", "A".repeat(1_400_000), "=".repeat(400_000));
        let args = format!(r#"{{"input":{},"from":"docx"}}"#, q(&padded));
        let reply = call(&server, "convert", &args);
        assert!(
            reply.contains("is larger than 1048576 bytes"),
            "{reply:.300}"
        );
    }

    #[test]
    fn the_decoded_length_of_base64_is_the_length_that_the_decoder_writes() {
        let bytes: Vec<u8> = (0..=255).cycle().take(1000).collect();
        for len in [0, 1, 2, 3, 4, 5, 998, 999, 1000] {
            let base64 = base64_encode(&bytes[..len]);
            let lines: String = base64
                .as_bytes()
                .chunks(76)
                .map(|line| format!(" {}\r\n", String::from_utf8_lossy(line)))
                .collect();
            for text in [base64, lines] {
                let decoded = weavon_archive::media::base64_decode(&text).unwrap();
                assert_eq!(base64_decoded_len(&text), decoded.len(), "{text}");
            }
        }
        let groups = "AAAA".repeat(3);
        for padding in [3, 4, 400] {
            let text = format!("{groups}{}", "=".repeat(padding));
            assert!(base64_decoded_len(&text) >= 9, "{padding}");
        }
    }

    const MAX_TOOLS_LIST_TOKENS: usize = 1200;

    #[test]
    fn mcp_tool_tokens() {
        let version = ProtocolVersion::LATEST;
        let result = list(version);
        println!("tools/list at protocol version {PROTOCOL_VERSION}");
        println!("{:<20} {:>6} {:>7}", "tool", "bytes", "tokens");
        for tool in TOOLS {
            let json = tool.json(version);
            let tokens = upper_token_estimate(&json);
            println!("{:<20} {:>6} {tokens:>7}", tool.name, json.len());
        }
        let tokens = upper_token_estimate(&result);
        println!(
            "{:<20} {:>6} {tokens:>7}",
            "tools/list result",
            result.len()
        );
        assert!(
            tokens <= MAX_TOOLS_LIST_TOKENS,
            "tools/list has {tokens} tokens, more than MAX_TOOLS_LIST_TOKENS"
        );
    }
}
