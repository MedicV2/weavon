//! The HTTP and CGI conversion services for Weavon.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use weavon::memory::MemoryLimit;
use worker::Isolation;

mod cgi;
mod channel;
mod citations;
mod cli;
mod cold_text;
mod convert;
mod http;
pub mod lsp;
pub mod mcp;
mod metrics;
mod params;
mod pool;
pub mod preview;
mod routes;
pub mod rpc;
mod server;
pub mod sse;
mod v1;
pub mod worker;
pub mod ws;

pub use cgi::{run_cgi, run_cgi_with_isolation};
pub use cli::{
    NATIVE_DEFAULT_BIND_ADDR, ServerArgError, ServerCliAction, parse_native_server_args,
    parse_server_args,
};
pub use lsp::{run_lsp_stdio, serve_lsp};
pub use mcp::{McpConfig, McpServer, bind_mcp_http, run_mcp_stdio};
pub use preview::{PreviewConfig, PreviewFormat, PreviewHandle, start_preview};
pub use server::{ServerHandle, bind_server, bind_server_with_limits, run_server};
pub use sse::ServeHandle;
pub use weavon_core::CompatMode;

const MAX_LUA_INSTRUCTIONS: u64 = 10_000_000;
const MAX_LUA_MEMORY_BYTES: usize = 32 << 20;
const MAX_LUA_FILTER_BYTES: usize = 64 << 10;

/// Settings for the HTTP conversion service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    /// The TCP port on which to listen. Zero selects an available port.
    pub port: u16,
    /// The request timeout in seconds.
    pub timeout_secs: u64,
    /// The local address on which to listen.
    pub bind_addr: String,
    /// Directory for the optional native web interface.
    pub ui: Option<std::path::PathBuf>,
    /// The server mode. [`CompatMode::Pandoc3_14`], the default, serves only
    /// the <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> routes. [`CompatMode::Native`] also serves `/healthz`,
    /// `/metrics` and the `/v1/` routes.
    pub compat: CompatMode,
    /// Lua source by filter name. Native `/v1/convert` selects a filter
    /// with `lua_filter=<name>`. The server checks the names and source sizes
    /// when it starts.
    pub lua_filters: BTreeMap<String, String>,
    /// Permits native `/v1/convert` to accept a UTF-8 Lua filter in the
    /// `X-Weavon-Lua-Filter` header. Use standard Base64 with padding.
    /// The default is `false`.
    ///
    /// The sandbox restricts files to a virtual file system and limits Lua
    /// memory, instructions, document tree expansion, and pattern matching.
    /// Enable inline filters for trusted clients. Authenticate clients when
    /// the service is reachable over a network. For untrusted multi-tenant
    /// deployments, run conversions in isolated processes.
    pub allow_inline_lua_filters: bool,
    /// The memory limit of one conversion in a child process. `None` is
    /// [`MemoryLimit::FACTOR`] times [`ServerLimits::max_body_bytes`].
    pub max_memory: Option<MemoryLimit>,
    /// Where a conversion runs.
    pub isolation: Isolation,
    /// Allowed browser origins for `Access-Control-Allow-Origin` in native
    /// mode. An empty list, the default, omits CORS response headers and
    /// refuses each cross-origin request with `403 Forbidden`. Add exact
    /// origins such as `https://app.example`, or `*` for wildcard access.
    /// Without `*`, a native server on a loopback address also refuses a
    /// request whose `Host` is not a loopback name or address. Compat mode
    /// ignores this list and keeps the Pandoc wildcard policy.
    pub cors_allow_origins: Vec<String>,
}

impl ServerConfig {
    /// Returns the settings with the server mode `mode`.
    #[must_use]
    pub fn with_compat(mut self, mode: CompatMode) -> Self {
        self.compat = mode;
        self
    }

    pub(crate) fn cors(&self, request: &http::Request) -> http::Cors<'_> {
        http::cors(request, self.compat, &self.cors_allow_origins)
    }

    pub(crate) fn validate_cors_origins(&self) -> std::io::Result<()> {
        if !self.compat.is_native() {
            return Ok(());
        }
        for origin in &self.cors_allow_origins {
            if !http::is_valid_cors_origin(origin) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    weavon_ast::join_text!("Invalid CORS origin `", origin, "`."),
                ));
            }
        }
        Ok(())
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            port: 3030,
            ui: None,
            timeout_secs: 2,
            bind_addr: "0.0.0.0".into(),
            compat: CompatMode::Pandoc3_14,
            lua_filters: BTreeMap::new(),
            allow_inline_lua_filters: false,
            max_memory: None,
            isolation: Isolation::InProcess,
            cors_allow_origins: Vec::new(),
        }
    }
}

/// Resource limits for the HTTP conversion service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerLimits {
    /// Maximum number of bytes in a request body after transfer decoding.
    pub max_body_bytes: usize,
    /// Maximum number of bytes in a response body.
    pub max_response_bytes: usize,
    /// Maximum number of Lua instructions per request. The server caps this
    /// value at 10,000,000. The runtime checks the count every 1,000 instructions.
    pub max_lua_instructions: u64,
    /// Maximum number of bytes in one Lua state. The server caps this value
    /// at 32 MiB and requires a positive value when Lua filters are enabled.
    pub max_lua_memory_bytes: usize,
    /// Maximum number of UTF-8 bytes in a Lua script. The server caps this
    /// value at 64 KiB. For inline scripts, it counts bytes after Base64 decoding.
    pub max_lua_filter_bytes: usize,
}

impl Default for ServerLimits {
    fn default() -> Self {
        Self {
            max_body_bytes: 16 << 20,
            max_response_bytes: 32 << 20,
            max_lua_instructions: MAX_LUA_INSTRUCTIONS,
            max_lua_memory_bytes: MAX_LUA_MEMORY_BYTES,
            max_lua_filter_bytes: MAX_LUA_FILTER_BYTES,
        }
    }
}

pub(crate) use weavon_core::error::{app_err, app_err_fmt};

/// Spawns a thread with an erased closure so `std::thread::Builder::spawn` and
/// `___rust_begin_short_backtrace` are monomorphized once across the crate.
#[inline(never)]
pub(crate) fn spawn_boxed(
    name: Option<String>,
    stack_size: Option<usize>,
    f: Box<dyn FnOnce() + Send>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    let mut builder = std::thread::Builder::new();
    if let Some(name) = name {
        builder = builder.name(name);
    }
    if let Some(stack_size) = stack_size {
        builder = builder.stack_size(stack_size);
    }
    builder.spawn(f)
}

pub(crate) fn try_increment_below(counter: &AtomicUsize, limit: usize) -> bool {
    let mut count = counter.load(Ordering::Acquire);
    while count < limit {
        match counter.compare_exchange_weak(count, count + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(observed) => count = observed,
        }
    }
    false
}
