//! The Model Context Protocol server (`weavon mcp`), protocol versions
//! `2025-06-18`, `2025-03-26` and `2024-11-05`, over stdio and Streamable
//! HTTP.
//!
//! Each tool call gets a new [`Context`] with a deadline. With a root, a
//! [`PolicyHost`] limits reads (and writes, with `allow_write`) to the root.
//! Without a root (sandbox mode), the host has no files and no network.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use weavon::ast::json::{JsonTape, JsonValue};
use weavon::memory::MemoryLimit;
use weavon::{
    CapabilityPolicy, CompatMode, ConfiguredNativeHost, Context, ConversionLimits,
    LOCAL_SERVER_INPUT, NetworkPolicy, PolicyHost, Reader, formats,
};

use crate::rpc::{self, Call, INTERNAL_ERROR, INVALID_PARAMS, METHOD_NOT_FOUND, quote as q};
use crate::worker::Isolation;
use tools::{Tool, ToolError};
mod child;
mod document;
mod edit;
mod handlers;
mod tools;
mod transport;

pub(crate) use child::ChildJob;
pub use child::MAX_CHILDREN;
pub(crate) use handlers::{pdf, standalone};
pub use transport::{bind_mcp_http, run_mcp_stdio, serve_stream};

/// The newest MCP protocol version of the server.
pub const PROTOCOL_VERSION: &str = ProtocolVersion::LATEST.as_str();
const MAX_SESSIONS: usize = 256;
/// A session that gets no request for this time ends.
const SESSION_IDLE: Duration = Duration::from_secs(30 * 60);
const CITATION_HOSTS: &[&str] = &[
    "api.crossref.org",
    "export.arxiv.org",
    "api.ncbi.nlm.nih.gov",
    "openlibrary.org",
];

/// The settings of the MCP server.
#[derive(Debug, Clone)]
pub struct McpConfig {
    /// The folder that file paths of tool calls must be in. `None` is
    /// sandbox mode: tools take only inline input.
    pub root: Option<PathBuf>,
    /// Permits the `edit` tool to write files in the root, and
    /// `resolve_citations` to write the citation lockfile.
    pub allow_write: bool,
    /// Permits fetches from the citation services.
    pub allow_network: bool,
    /// The bearer token that Streamable HTTP requests must send.
    pub token: Option<String>,
    /// The time limit of one tool call.
    pub timeout: Duration,
    /// The largest input file in bytes. [`ConversionLimits::local_server`] sets the
    /// other limits of a call from this value.
    pub max_input: u64,
    /// The memory limit of one tool call in a child process. `None` is
    /// [`MemoryLimit::FACTOR`] times [`McpConfig::max_input`].
    pub max_memory: Option<MemoryLimit>,
    /// Where a tool call runs.
    pub isolation: Isolation,
}

const MIB: u64 = 1 << 20;
/// The frame bytes of one input byte in the worst case. `\u001f` is the
/// longest JSON escape.
const FRAME_BYTES_PER_INPUT_BYTE: u64 = 6;
/// The frame bytes for the other members of a tool call.
const FRAME_ROOM: u64 = MIB;
/// The response bytes of one output byte in the worst case. From
/// `2025-06-18`, a result holds its output in `structuredContent` and again
/// in the JSON text of `content`. The longest escape of one byte is
/// `\u001f` in the first copy and `\\u001f` in the second copy.
const RESPONSE_BYTES_PER_OUTPUT_BYTE: u64 = 13;

/// The largest value of `weavon mcp --max-input`, in mebibytes. With a
/// larger value, the frame limit does not fit in a `usize`.
#[allow(
    clippy::cast_possible_truncation,
    reason = "a usize has 64 bits or less, so it fits in a u64"
)]
pub const MAX_INPUT_MIB: u64 = (usize::MAX as u64 - FRAME_ROOM) / FRAME_BYTES_PER_INPUT_BYTE / MIB;

impl McpConfig {
    /// Returns the memory limit of one tool call in a child process.
    pub fn memory_limit(&self) -> MemoryLimit {
        self.max_memory
            .unwrap_or_else(|| MemoryLimit::for_input(self.max_input))
    }

    /// Returns the largest message, in bytes. It holds one inline document
    /// of [`McpConfig::max_input`] bytes in which each byte has the longest
    /// JSON escape, and 1 MiB for the other members.
    pub fn max_frame(&self) -> usize {
        let bytes = self
            .max_input
            .saturating_mul(FRAME_BYTES_PER_INPUT_BYTE)
            .saturating_add(FRAME_ROOM);
        usize::try_from(bytes).unwrap_or(usize::MAX)
    }

    /// Returns the largest response, in bytes. It holds a result of
    /// protocol version `2025-06-18` with one output of the output limit of
    /// [`ConversionLimits::local_server`] in which each byte has the longest
    /// JSON escape, and 1 MiB for the other members.
    pub fn max_response(&self) -> usize {
        let bytes = ConversionLimits::local_server(self.max_input)
            .limits
            .max_output_size
            .saturating_mul(RESPONSE_BYTES_PER_OUTPUT_BYTE)
            .saturating_add(FRAME_ROOM);
        usize::try_from(bytes).unwrap_or(usize::MAX)
    }
}

/// Returns the refusal of a `what` that is larger than `limit` bytes, for a
/// server with the input limit `max_input`.
fn too_large(what: &str, limit: u64, max_input: u64) -> String {
    if max_input.is_multiple_of(MIB) {
        format!(
            "the {what} is larger than {limit} bytes, the limit that --max-input {} sets",
            max_input / MIB
        )
    } else {
        weavon_ast::join_text!("the ", what, " is larger than ", limit, " bytes")
    }
}

/// Returns `true` when `input` is Base64 because `from` names a binary
/// format.
fn binary_input(a: Args<'_>) -> bool {
    a.str("from")
        .and_then(|from| formats::reader_with_mode(from, CompatMode::Native))
        .is_some_and(|reader| matches!(reader, Reader::Binary(_)))
}

impl Default for McpConfig {
    fn default() -> Self {
        McpConfig {
            root: None,
            allow_write: false,
            allow_network: false,
            token: None,
            timeout: Duration::from_secs(30),
            max_input: LOCAL_SERVER_INPUT,
            max_memory: None,
            isolation: Isolation::InProcess,
        }
    }
}

/// The protocol state of an MCP server, shared by the transports.
#[derive(Debug)]
pub struct McpServer {
    config: McpConfig,
    root: Option<String>,
    children: AtomicUsize,
    scan: InjectionScan,
}

/// Adds source text and injection diagnostics for one input.
pub type InjectionScan = fn(
    Vec<u8>,
    Option<&str>,
    Option<weavon::FormatId>,
    &mut weavon::SourceMap,
    &mut Vec<weavon::Diagnostic>,
);

pub(crate) use document::scan_injection;

type Fail = (i64, String);

struct Response {
    json: Option<String>,
    negotiated: Option<ProtocolVersion>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ProtocolVersion {
    V2024_11_05,
    V2025_03_26,
    V2025_06_18,
}

impl ProtocolVersion {
    const LATEST: Self = Self::V2025_06_18;
    /// The version of a request when no `initialize` request and no
    /// `MCP-Protocol-Version` header names one, as the specification asks.
    const ASSUMED: Self = Self::V2025_03_26;

    const fn as_str(self) -> &'static str {
        match self {
            Self::V2024_11_05 => "2024-11-05",
            Self::V2025_03_26 => "2025-03-26",
            Self::V2025_06_18 => "2025-06-18",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [Self::V2024_11_05, Self::V2025_03_26, Self::V2025_06_18]
            .into_iter()
            .find(|version| version.as_str() == text)
    }

    fn negotiate(requested: Option<&str>) -> Self {
        requested.and_then(Self::parse).unwrap_or(Self::LATEST)
    }

    fn refusal(self, root: JsonValue<'_>) -> Option<&'static str> {
        if !root.is_array() {
            return None;
        }
        if self >= Self::V2025_06_18 {
            return Some("protocol version 2025-06-18 has no batches");
        }
        root.items()
            .any(|message| message.lookup("method").and_then(|m| m.as_str()) == Some("initialize"))
            .then_some("an initialize request cannot be in a batch")
    }
}

#[derive(Clone, Copy)]
struct Args<'t>(Option<JsonValue<'t>>);

impl<'t> Args<'t> {
    fn str(self, key: &str) -> Option<&'t str> {
        self.0?.lookup(key)?.as_str()
    }
    fn num(self, key: &str) -> Option<usize> {
        usize::try_from(self.0?.lookup(key)?.as_u64()?).ok()
    }
    fn flag(self, key: &str) -> bool {
        self.0
            .and_then(|args| args.lookup(key))
            .and_then(|value| value.as_bool())
            .unwrap_or(false)
    }
    fn need(self, key: &str) -> Result<&'t str, ToolError> {
        self.str(key)
            .ok_or_else(|| ToolError::option(weavon_data::concat3("missing argument `", key, "`")))
    }
}

impl McpServer {
    /// Makes a server. The root becomes its canonical path.
    ///
    /// # Errors
    ///
    /// The server cannot resolve the configured root path.
    pub fn new(config: McpConfig) -> io::Result<Self> {
        Self::with_scan(config, scan_injection)
    }

    /// Makes a server that calls `scan` to check for prompt injection.
    ///
    /// # Errors
    ///
    /// The server cannot resolve the configured root path.
    pub fn with_scan(config: McpConfig, scan: InjectionScan) -> io::Result<Self> {
        let root = match &config.root {
            Some(root) => Some(std::fs::canonicalize(root)?.to_string_lossy().into_owned()),
            None => None,
        };
        Ok(McpServer {
            config,
            root,
            children: AtomicUsize::new(0),
            scan,
        })
    }

    /// Returns the settings.
    pub fn config(&self) -> &McpConfig {
        &self.config
    }

    /// Handles one JSON-RPC message or batch and returns the response, or
    /// `None` when no message needs one. All messages of a batch share one
    /// time limit, [`McpConfig::timeout`]. This call keeps no session, so a
    /// tool call gets the results of protocol version `2025-03-26`.
    pub fn handle(&self, bytes: &[u8]) -> Option<String> {
        match self.respond(rpc::parse(bytes), bytes.len(), ProtocolVersion::ASSUMED) {
            Ok(response) => response.json,
            Err(refusal) => Some(refusal),
        }
    }

    fn respond(
        &self,
        parsed: Result<JsonTape<'_>, String>,
        message_len: usize,
        version: ProtocolVersion,
    ) -> Result<Response, String> {
        if let Ok(tape) = &parsed
            && let Some(message) = version.refusal(tape.root())
        {
            return Err(rpc::error("null", rpc::INVALID_REQUEST, message));
        }
        let deadline = Instant::now().checked_add(self.config.timeout);
        let mut negotiated = None;
        let max_response = self.config.max_response();
        let json = rpc::dispatch_parsed(parsed, deadline, max_response, &mut |call| {
            let result = match call.method {
                "initialize" => {
                    let requested = call.param("protocolVersion").and_then(|v| v.as_str());
                    let offered = ProtocolVersion::negotiate(requested);
                    if call.id.is_some() {
                        negotiated = Some(offered);
                    }
                    Ok(initialize(offered))
                }
                "ping" => Ok("{}".to_owned()),
                "tools/list" => Ok(tools::list(version)),
                "tools/call" => self.tools_call(call, deadline, message_len, version),
                method => Err((
                    METHOD_NOT_FOUND,
                    weavon_data::concat2("unknown method ", method),
                )),
            };
            call.id?;
            let id = call.id_json();
            Some(match result {
                Ok(result) => rpc::response(&id, &result),
                Err((code, message)) => rpc::error(&id, code, &message),
            })
        });
        Ok(Response { json, negotiated })
    }

    fn context(&self, deadline: Option<Instant>, tool: &Tool) -> Context {
        let mut context = match &self.root {
            None => Context::pure(),
            Some(root) => {
                let mut policy = CapabilityPolicy::deny_all().allow_read_root(root.as_str());
                if self.config.allow_write && tool.writes() {
                    policy = policy.allow_write_root(root.as_str());
                }
                let mut network = NetworkPolicy::Disabled;
                if self.config.allow_network && tool.open_world() {
                    network = NetworkPolicy::Enabled;
                    for host in CITATION_HOSTS {
                        policy = policy.allow_network_host(*host);
                    }
                }
                let host = PolicyHost::new(ConfiguredNativeHost::new(network), policy);
                Context::new(Box::new(host))
            }
        };
        context.set_compat_mode(CompatMode::Native);
        context.set_conversion_limits(ConversionLimits::local_server(self.config.max_input));
        context.set_deadline(deadline);
        context
    }

    fn tools_call(
        &self,
        call: Call<'_>,
        deadline: Option<Instant>,
        message_len: usize,
        version: ProtocolVersion,
    ) -> Result<String, Fail> {
        match &self.config.isolation {
            Isolation::InProcess => self.call_tool(call.params, deadline, version),
            Isolation::Children(program) => {
                self.call_in_child(program, call.params, deadline, message_len, version)
            }
        }
    }

    fn call_tool(
        &self,
        params: Option<JsonValue<'_>>,
        deadline: Option<Instant>,
        version: ProtocolVersion,
    ) -> Result<String, Fail> {
        let param = |key: &str| params.and_then(|params| params.lookup(key));
        let name = param("name")
            .and_then(|name| name.as_str())
            .ok_or((INVALID_PARAMS, "missing tool name".to_owned()))?;
        let tool = tools::find(name)
            .ok_or_else(|| (INVALID_PARAMS, weavon_data::concat2("unknown tool: ", name)))?;
        let raw_args = param("arguments");
        tool.validate(raw_args)?;
        let mut cx = self.context(deadline, tool);
        let result = tool.call(self, Args(raw_args), &mut cx, version);
        if result.len() > self.config.max_response() {
            return Err((INTERNAL_ERROR, "the response is too large".to_owned()));
        }
        Ok(result)
    }
}

fn initialize(version: ProtocolVersion) -> String {
    format!(
        r#"{{"protocolVersion":"{}","capabilities":{{"tools":{{"listChanged":false}}}},"serverInfo":{{"name":"weavon","version":"{}"}},"instructions":{}}}"#,
        version.as_str(),
        weavon::WEAVON_VERSION,
        q(crate::cold_text::get(crate::cold_text::MCP_INSTRUCTIONS)),
    )
}

#[cfg(test)]
fn call(server: &McpServer, tool: &str, args: &str) -> String {
    let message = format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"{tool}","arguments":{args}}}}}"#
    );
    server.handle(message.as_bytes()).unwrap()
}

#[cfg(test)]
fn session(
    server: &McpServer,
    version: &str,
    requests: &[serde_json::Value],
) -> Vec<serde_json::Value> {
    let init = serde_json::json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": version}});
    let input: String = std::iter::once(&init)
        .chain(requests)
        .map(|message| weavon_ast::join_text!(message, "\n"))
        .collect();
    let mut out = Vec::new();
    serve_stream(server, &mut input.as_bytes(), &mut out).unwrap();
    let out = String::from_utf8(out).unwrap();
    let mut replies: Vec<serde_json::Value> = out
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    replies.remove(0);
    replies
}

#[cfg(test)]
fn tool_call(tool: &str, arguments: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": arguments}})
}

#[cfg(test)]
fn temp_root(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("weavon-mcp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[cfg(test)]
fn structured(
    server: &McpServer,
    tool: &str,
    arguments: serde_json::Value,
) -> (bool, serde_json::Value) {
    let mut reply = session(server, PROTOCOL_VERSION, &[tool_call(tool, arguments)]).remove(0);
    let result = reply["result"].take();
    (
        result["isError"] == true,
        result["structuredContent"].clone(),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn initialize_offers_the_requested_version_or_the_latest() {
        let server = McpServer::new(McpConfig::default()).unwrap();
        let offered = |params: &str| {
            let message =
                format!(r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{params}}}"#);
            let reply: Value =
                serde_json::from_str(&server.handle(message.as_bytes()).unwrap()).unwrap();
            reply["result"]["protocolVersion"].clone()
        };
        for version in ["2025-06-18", "2025-03-26", "2024-11-05"] {
            let params = format!(r#"{{"protocolVersion":"{version}"}}"#);
            assert_eq!(offered(&params), version);
        }
        for params in [
            r#"{"protocolVersion":"2099-01-01"}"#,
            r#"{"protocolVersion":20250618}"#,
            "{}",
        ] {
            assert_eq!(offered(params), "2025-06-18", "{params}");
        }
        assert_eq!(PROTOCOL_VERSION, "2025-06-18");
    }

    #[test]
    fn a_session_gets_the_results_of_its_version() {
        let server = McpServer::new(McpConfig::default()).unwrap();
        let fmt = tool_call("fmt", json!({"input": "Title\n=====\n"}));
        let result = |version: &str| {
            let mut reply = session(&server, version, std::slice::from_ref(&fmt)).remove(0);
            reply["result"].take()
        };
        let latest = result("2025-06-18");
        let root = json!({"schema": "weavon.mcp.fmt", "schema_version": "1.0", "untrusted": true, "text": "# Title\n"});
        assert_eq!(latest["structuredContent"], root);
        assert_eq!(latest["content"][0]["type"], "text");
        let text = latest["content"][0]["text"].as_str().unwrap();
        assert_eq!(serde_json::from_str::<Value>(text).unwrap(), root);
        assert_eq!(latest["isError"], false);
        for version in ["2025-03-26", "2024-11-05"] {
            assert_eq!(
                result(version),
                json!({"content": [{"type": "text", "text": "# Title\n"}], "isError": false, "_meta": {"untrusted": true}}),
                "{version}"
            );
        }
        let alone = server.handle(fmt.to_string().as_bytes()).unwrap();
        assert!(!alone.contains("structuredContent"), "{alone}");
    }

    #[test]
    fn only_versions_before_2025_06_18_take_batches_and_no_batch_holds_initialize() {
        let server = McpServer::new(McpConfig::default()).unwrap();
        let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}});
        let refusal = |message: &str| json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": message}});
        let pong = json!({"jsonrpc": "2.0", "id": 1, "result": {}});
        let batch = json!([ping, ping]);
        assert_eq!(
            session(&server, "2025-06-18", &[batch.clone(), ping.clone()]),
            [
                refusal("protocol version 2025-06-18 has no batches"),
                pong.clone()
            ]
        );
        for version in ["2025-03-26", "2024-11-05"] {
            let with_init = json!([init, ping]);
            assert_eq!(
                session(&server, version, &[batch.clone(), with_init]),
                [
                    json!([pong, pong]),
                    refusal("an initialize request cannot be in a batch")
                ],
                "{version}"
            );
        }
        let alone: Value = serde_json::from_str(
            &server
                .handle(json!([init, ping]).to_string().as_bytes())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(alone, refusal("an initialize request cannot be in a batch"));
    }

    #[test]
    fn initializes_and_lists_six_tools() {
        let server = McpServer::new(McpConfig::default()).unwrap();
        let init = server
            .handle(br#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#)
            .unwrap();
        assert!(init.contains(r#""protocolVersion":"2025-03-26""#), "{init}");
        assert!(
            server
                .handle(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
                .is_none()
        );
        let list = server
            .handle(br#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
            .unwrap();
        assert_eq!(list.matches(r#""inputSchema""#).count(), 6);
        assert!(
            server
                .handle(br#"{"jsonrpc":"2.0","id":3,"method":"nope"}"#)
                .unwrap()
                .contains("-32601")
        );
    }

    #[test]
    fn a_batch_shares_one_deadline_and_has_a_length_limit() {
        let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let batch = |n: usize| format!("[{}]", vec![ping; n].join(","));
        let expired = McpServer::new(McpConfig {
            timeout: Duration::ZERO,
            ..McpConfig::default()
        })
        .unwrap();
        let reply = expired.handle(batch(2).as_bytes()).unwrap();
        assert_eq!(reply.matches("the deadline passed").count(), 2, "{reply}");
        let server = McpServer::new(McpConfig::default()).unwrap();
        let reply = server
            .handle(batch(rpc::MAX_BATCH_LEN + 1).as_bytes())
            .unwrap();
        assert!(
            reply.starts_with('{') && reply.contains("-32600"),
            "{reply}"
        );
        assert!(server.handle(b"[]").unwrap().contains("-32600"));
        let null_id = server
            .handle(br#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#)
            .unwrap();
        assert_eq!(null_id, r#"{"jsonrpc":"2.0","id":null,"result":{}}"#);
    }

    #[test]
    fn serves_a_line_stream() {
        let server = McpServer::new(McpConfig::default()).unwrap();
        let mut out = Vec::new();
        serve_stream(
            &server,
            &mut &b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n"[..],
            &mut out,
        )
        .unwrap();
        assert_eq!(out, b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n");
    }

    #[test]
    fn validates_argument_types_and_advertises_instructions() {
        let server = McpServer::new(McpConfig::default()).unwrap();
        let init = server
            .handle(br#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#)
            .unwrap();
        assert!(init.contains(r#""instructions":"#), "{init}");
        let bad_bool = call(
            &server,
            "convert",
            r##"{"input":"# Hi","to":"html","standalone":"true"}"##,
        );
        assert!(
            bad_bool.contains("-32602")
                && bad_bool.contains("standalone")
                && bad_bool.contains("boolean"),
            "{bad_bool}"
        );
        let bad_int = call(&server, "chunk", r##"{"input":"# Hi","max_tokens":"100"}"##);
        assert!(
            bad_int.contains("-32602")
                && bad_int.contains("max_tokens")
                && bad_int.contains("an integer"),
            "{bad_int}"
        );
        let bad_str = call(&server, "convert", r#"{"input":123}"#);
        assert!(
            bad_str.contains("-32602") && bad_str.contains("input") && bad_str.contains("string"),
            "{bad_str}"
        );
        let unknown_key = call(
            &server,
            "convert",
            r##"{"input":"# Hi","form":"markdown"}"##,
        );
        assert!(
            unknown_key.contains("-32602")
                && unknown_key.contains("unknown argument")
                && unknown_key.contains("`from`"),
            "{unknown_key}"
        );
        let missing_src = call(&server, "convert", r#"{"to":"html"}"#);
        assert!(
            missing_src.contains(r#""isError":true"#)
                && missing_src.contains("`input`")
                && missing_src.contains("`path`"),
            "{missing_src}"
        );
        let list = server
            .handle(br#"{"jsonrpc":"2.0","id":9,"method":"tools/list"}"#)
            .unwrap();
        assert!(list.contains(r#""additionalProperties":false"#), "{list}");
        let with_from = call(
            &server,
            "resolve_citations",
            r#"{"input":"See [@a].","from":"markdown","bibliography":"@a{\n@b,x"}"#,
        );
        assert!(!with_from.contains("-32602"), "{with_from}");
        let bad_mode = call(
            &server,
            "resolve_citations",
            r#"{"input":"See [@a].","mode":"updte"}"#,
        );
        assert!(
            bad_mode.contains(r#""isError":true"#) && bad_mode.contains("invalid `mode`"),
            "{bad_mode}"
        );
    }
}
