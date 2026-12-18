//! Sandboxed pure-Rust WebAssembly filter engine for Weavon.
//!
//! A WebAssembly filter changes a Pandoc document. The engine gives the
//! document to the filter as Pandoc JSON and reads the changed document
//! back. The engine is an interpreter with no `unsafe` code and no
//! dependency outside Weavon, so it runs in the program, in the server and
//! in a browser.
//!
//! # Filter ABIs
//!
//! The engine finds the ABI (application binary interface) from the exports:
//!
//! 1. **Weavon reactor ABI.** The module exports `memory`,
//!    `weavon_filter_alloc(len: i32) -> i32` and
//!    `weavon_filter_run(ptr: i32, len: i32) -> i64`. The engine calls
//!    `_initialize` when the module exports it. Then it calls
//!    `weavon_filter_alloc`, writes the input JSON at the pointer, and calls
//!    `weavon_filter_run`. The result is `(out_ptr << 32) | out_len`: the
//!    output JSON in linear memory. When the module exports
//!    `weavon_filter_free(ptr: i32, len: i32)`, the engine calls it on the
//!    output after the copy.
//! 2. **WASI preview 1 command.** The module exports `_start`. Standard
//!    input is the input JSON; standard output is the output JSON. A call
//!    of `proc_exit` sets the exit status.
//!
//! # Plugin interface
//!
//! [`run_plugin_to_writer`] runs a module of the plugin interface
//! `weavon-plugin-1` (ADR 0013). The plugin reads its input at offsets and
//! writes its output while it runs, so its memory does not depend on the
//! input size. The module imports functions only from the module `weavon`:
//!
//! | Import | Type | Effect |
//! | --- | --- | --- |
//! | `input_size` | `() -> i64` | Gives the input size in bytes. |
//! | `read_at` | `(offset: i64, ptr: i32, len: i32) -> i32` | Copies up to `len` input bytes from `offset` to `ptr`, and gives the byte count. The count is 0 at the end of the input. |
//! | `write` | `(ptr: i32, len: i32) -> i32` | Adds `len` bytes from `ptr` to the output, and gives 0. |
//!
//! A call that fails a check gives a negative [`PluginErrorCode`] and moves
//! no byte. The module exports `memory` and `weavon_plugin_run() -> i32`.
//! The engine calls `weavon_plugin_run` once, and the status 0 is success.
//! [`PluginLimits`] sets the read, memory and output limits and the fuel.
//! The fuel counts each executed instruction, each byte that `read_at`
//! copies, and the bytes that `write` copies.
//! [`run_plugin_to_writer_with_context`] also stops the plugin when the
//! cancel token or the deadline of a [`Context`] stops the conversion.
//!
//! # Sandbox
//!
//! - No host file, directory, socket, environment variable, clock or random
//!   source is reachable. `fd_prestat_get` gives `EBADF`, so the filter has
//!   no preopened directory. `path_*`, `sock_*` and `fd_readdir` give
//!   `EACCES`; other WASI functions give `ENOSYS`.
//! - The arguments and the environment are only the values that the caller
//!   gives. The clocks give the used fuel as nanoseconds, and `random_get`
//!   gives a fixed sequence, so each run gives the same output.
//! - [`WasmFilterLimits`] sets the largest module, fuel (instructions),
//!   memory, call depth, value stack, table and output. The engine checks
//!   a size before it allocates memory for it. It checks the cancel token
//!   and the deadline of the [`Context`] each 4,096 fuel units, and also
//!   during decoding and validation.
//! - Fixed caps bound the decoder and the validator: the number of each
//!   kind of module item, the number of tables (64), the elements of all
//!   element segments (262,144), the `br_table` targets (262,144), the
//!   compiled operations (2,000,000) and the validation work.
//!
//! # Supported WebAssembly
//!
//! WebAssembly 1.0 and the proposals that `rustc` enables by default for
//! `wasm32-unknown-unknown` and `wasm32-wasip1`: sign extension,
//! non-trapping float-to-int conversion, bulk memory, reference types and
//! multi-value. SIMD, threads, exception handling, tail calls, garbage
//! collection, memory64, multiple memories and components give
//! [`WasmError::UnsupportedFeature`].
//!
//! ```
//! use weavon_core::{Context, PureHost};
//! use weavon_wasm_filter::{WasmError, WasmFilterLimits, run_module};
//!
//! let context = Context::new(Box::new(PureHost::default()));
//! let limits = WasmFilterLimits::default();
//! let run = run_module(b"\0asm\x0d\0\x01\0", b"{}", &[], &[], &limits, &context);
//! assert!(matches!(run.status, Err(WasmError::UnsupportedFeature(_))));
//! ```

#![forbid(unsafe_code)]

use weavon_ast::slicing::CopyExt as _;

mod decode;
mod exec;
mod plugin;
mod validate;
mod wasi;

pub use plugin::{
    PluginError, PluginErrorCode, PluginLimits, PluginStats, run_plugin, run_plugin_to_writer,
    run_plugin_to_writer_with_context, run_plugin_with_context,
};

use std::fmt;
use std::time::Instant;

use weavon_ast::Pandoc;
use weavon_core::{CancelToken, Context, Error, Result, Text};

/// The limits of one filter run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WasmFilterLimits {
    /// The largest module size in bytes.
    pub max_module_bytes: usize,
    /// The largest number of executed instructions. Bulk memory and table
    /// operations and the WASI input and output use one more unit for each
    /// 64 bytes or 16 elements.
    pub max_fuel: u64,
    /// The largest linear memory in bytes.
    pub max_memory_bytes: u64,
    /// The largest number of active function calls.
    pub max_call_depth: u32,
    /// The largest number of values (locals and operands) of all active
    /// calls.
    pub max_value_stack: u32,
    /// The largest number of elements of all tables together. The limit
    /// applies at instantiation and at each `table.grow`.
    pub max_table_elements: u32,
    /// The largest output size in bytes. The output limit of the
    /// [`Context`] also applies.
    pub max_output_bytes: u64,
}

impl Default for WasmFilterLimits {
    fn default() -> Self {
        WasmFilterLimits {
            max_module_bytes: 16 << 20,
            max_fuel: 50_000_000,
            max_memory_bytes: 32 << 20,
            max_call_depth: 256,
            max_value_stack: 4096,
            max_table_elements: 65_536,
            max_output_bytes: 64 << 20,
        }
    }
}

/// An error of a filter run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WasmError {
    /// The bytes are not a WebAssembly module.
    Malformed(String),
    /// The module does not pass validation.
    Invalid(String),
    /// The module uses a WebAssembly proposal or a WASI version that the
    /// engine does not support. Another runtime can possibly run it.
    UnsupportedFeature(String),
    /// An import is not available.
    Link(String),
    /// The filter stopped with a trap.
    Trap(String),
    /// The filter reached a sandbox limit.
    Limit(String),
    /// The module does not follow a filter ABI.
    Abi(String),
    /// The filter called `proc_exit`. [`run_module`] gives this status as
    /// the exit code, not as an error.
    Exit(i32),
    /// The cancel token or the deadline of the [`Context`] stopped the run.
    Interrupted(Error),
}

impl fmt::Display for WasmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WasmError::Malformed(m) => write!(f, "malformed WebAssembly module: {m}"),
            WasmError::Invalid(m) => write!(f, "invalid WebAssembly module: {m}"),
            WasmError::UnsupportedFeature(m) => write!(f, "unsupported WebAssembly feature: {m}"),
            WasmError::Link(m) => write!(f, "WebAssembly link error: {m}"),
            WasmError::Trap(m) => write!(f, "WebAssembly trap: {m}"),
            WasmError::Limit(m) => write!(f, "WebAssembly sandbox limit: {m}"),
            WasmError::Abi(m) => write!(f, "WebAssembly filter ABI: {m}"),
            WasmError::Exit(code) => write!(f, "Filter returned error status {code}"),
            WasmError::Interrupted(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for WasmError {}

/// A limit error: `what` exceeds `limit`.
#[cold]
#[inline(never)]
pub(crate) fn limit_error(what: &str, limit: u64) -> WasmError {
    WasmError::Limit(weavon_ast::join_text!(
        what,
        " exceeds the limit of ",
        limit
    ))
}

/// The number of work units between two checks of the cancel token and the
/// deadline.
pub(crate) const POLL: u64 = 4_096;

/// Checks the cancel token and the deadline of a [`Context`] each [`POLL`]
/// work units. The decoder and the validator use it.
pub(crate) struct Poller {
    cancel: Option<CancelToken>,
    deadline: Option<Instant>,
    work: u64,
    next: u64,
}

impl Poller {
    pub(crate) fn new(context: &Context) -> Self {
        Poller {
            cancel: context.cancel_token().cloned(),
            deadline: context.deadline(),
            ..Poller::unbounded()
        }
    }

    pub(crate) fn unbounded() -> Self {
        Poller {
            cancel: None,
            deadline: None,
            work: 0,
            next: 0,
        }
    }

    /// Records `units` of work. The first call always checks.
    pub(crate) fn tick(&mut self, units: u64) -> std::result::Result<(), WasmError> {
        self.work = self.work.saturating_add(units);
        if self.work < self.next {
            return Ok(());
        }
        self.next = self.work.saturating_add(POLL);
        if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            return Err(WasmError::Interrupted(Error::Cancelled));
        }
        Context::check_deadline_at(self.deadline).map_err(WasmError::Interrupted)
    }
}

/// The result of [`run_module`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleOutput {
    /// The exit status (0 for success), or the error that stopped the run.
    pub status: std::result::Result<i32, WasmError>,
    /// The output JSON.
    pub stdout: Vec<u8>,
    /// The standard error text of the filter, at most 1 MiB.
    pub stderr: Vec<u8>,
}

/// Runs a filter module on the input JSON. `args` are the WASI arguments
/// (by convention the filter path and the target format), and `env` is the
/// complete WASI environment.
pub fn run_module(
    wasm: &[u8],
    input: &[u8],
    args: &[Text],
    env: &[(Text, Text)],
    limits: &WasmFilterLimits,
    context: &Context,
) -> ModuleOutput {
    let mut output = ModuleOutput {
        status: Ok(0),
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    output.status = run(wasm, input, args, env, limits, context, &mut output);
    output
}

/// The exports of the Weavon reactor ABI.
#[derive(Clone, Copy)]
struct Reactor {
    init: Option<u32>,
    alloc: u32,
    run: u32,
    free: Option<u32>,
}

#[derive(Clone, Copy)]
enum Abi {
    Reactor(Reactor),
    Command { start: u32 },
}

fn detect(module: &decode::Module<'_>) -> std::result::Result<Abi, WasmError> {
    use decode::ValType::{I32, I64};
    // `None` when the module does not export `name`, `Some(None)` when the
    // export has a different type.
    let typed = |name: &str, params: &[decode::ValType], results: &[decode::ValType]| {
        let func = module.export_func(name)?;
        let ty = module.func_type(func);
        Some((ty.params == params && ty.results == results).then_some(func))
    };
    let optional =
        |name: &str, params: &[decode::ValType], signature: &str| match typed(name, params, &[]) {
            Some(Some(func)) => Ok(Some(func)),
            Some(None) => Err(WasmError::Abi(weavon_ast::join_text!(
                name,
                " must have type ",
                signature
            ))),
            None => Ok(None),
        };
    if let Some(run) = typed("weavon_filter_run", &[I32, I32], &[I64]) {
        let alloc = typed("weavon_filter_alloc", &[I32], &[I32]).flatten();
        let memory = module
            .exports
            .iter()
            .any(|export| export.kind == 2 && export.name == "memory");
        let (Some(run), Some(alloc), true) = (run, alloc, memory) else {
            return Err(WasmError::Abi(
                "a reactor filter needs an exported memory, \
                 weavon_filter_alloc(i32) -> i32 and weavon_filter_run(i32, i32) -> i64"
                    .into(),
            ));
        };
        return Ok(Abi::Reactor(Reactor {
            init: optional("_initialize", &[], "[] -> []")?,
            alloc,
            run,
            free: optional("weavon_filter_free", &[I32, I32], "[i32, i32] -> []")?,
        }));
    }
    match typed("_start", &[], &[]) {
        Some(Some(start)) => Ok(Abi::Command { start }),
        Some(None) => Err(WasmError::Abi("_start must have type [] -> []".into())),
        None => Err(WasmError::Abi(
            "the module exports neither _start nor weavon_filter_run".into(),
        )),
    }
}

fn run(
    wasm: &[u8],
    input: &[u8],
    args: &[Text],
    env: &[(Text, Text)],
    limits: &WasmFilterLimits,
    context: &Context,
    output: &mut ModuleOutput,
) -> std::result::Result<i32, WasmError> {
    if wasm.len() > limits.max_module_bytes {
        return Err(limit_error(
            "the module size in bytes",
            limits.max_module_bytes as u64,
        ));
    }
    let mut poller = Poller::new(context);
    poller.tick(0)?;
    let module = decode::parse(wasm, &mut poller)?;
    let abi = detect(&module)?;
    let codes = validate::compile(&module, &mut poller)?;
    let max_output = limits.max_output_bytes.min(context.limits.max_output_size);
    let max_output = usize::try_from(max_output).unwrap_or(usize::MAX);
    let wasi = wasi::Wasi::new(input, args, env, max_output);
    let mut instance = exec::Instance::new(&module, &codes, limits, wasi, context)?;
    let result = instance.initialize().and_then(|()| match abi {
        Abi::Command { start } => instance.invoke(start, &[]).map(|_| None),
        Abi::Reactor(exports) => reactor(&mut instance, exports, input, max_output).map(Some),
    });
    output.stdout = std::mem::take(&mut instance.wasi.stdout);
    output.stderr = std::mem::take(&mut instance.wasi.stderr);
    match result {
        Ok(Some(json)) => {
            output.stdout = json;
            Ok(0)
        }
        Ok(None) => Ok(0),
        Err(WasmError::Exit(code)) => Ok(code),
        Err(WasmError::Trap(message)) if instance.memory_limit_hit => Err(WasmError::Limit(
            weavon_ast::join_text!(message, "; memory.grow failed at the memory limit"),
        )),
        Err(error) => Err(error),
    }
}

fn reactor(
    instance: &mut exec::Instance<'_>,
    exports: Reactor,
    input: &[u8],
    max_output: usize,
) -> std::result::Result<Vec<u8>, WasmError> {
    let Reactor {
        init,
        alloc,
        run,
        free,
    } = exports;
    if let Some(init) = init {
        instance.invoke(init, &[])?;
    }
    let Some(len) = u32::try_from(input.len())
        .ok()
        .filter(|&len| len <= i32::MAX as u32)
    else {
        return Err(WasmError::Limit("the input is larger than 2 GiB".into()));
    };
    let first = |values: Vec<u64>| values.first().copied().unwrap_or(0);
    let pointer = first(instance.invoke(alloc, &[u64::from(len)])?) as u32;
    instance.charge(u64::from(len) >> 6)?;
    exec::slice_mut(&mut instance.memory, u64::from(pointer), u64::from(len))
        .map_err(|_| WasmError::Abi("weavon_filter_alloc gave a pointer outside memory".into()))?
        .copy_all(input);
    let result = first(instance.invoke(run, &[u64::from(pointer), u64::from(len)])?);
    let (out_pointer, out_len) = (result >> 32, result & 0xFFFF_FFFF);
    if out_len > max_output as u64 {
        return Err(limit_error(
            "the filter output size in bytes",
            max_output as u64,
        ));
    }
    let json = exec::slice(&instance.memory, out_pointer, out_len)
        .map_err(|_| WasmError::Abi("weavon_filter_run gave output outside memory".into()))?
        .to_vec();
    if let Some(free) = free {
        instance.invoke(free, &[out_pointer, out_len])?;
    }
    Ok(json)
}

/// Runs a filter module on input JSON and gives the output JSON. A
/// non-zero exit status is an error. `args` and `env` are as for
/// [`run_module`]; the first argument is the filter name in an error.
pub fn run_wasm_filter_bytes(
    wasm_bytes: &[u8],
    input: &[u8],
    args: &[Text],
    env: &[(Text, Text)],
    limits: &WasmFilterLimits,
    context: &mut Context,
) -> Result<Vec<u8>> {
    let name = args.first().map_or("wasm filter", Text::as_str);
    let failure = |message: String| Error::Filter {
        filter: name.into(),
        message: message.into(),
    };
    let output = run_module(wasm_bytes, input, args, env, limits, context);
    match output.status {
        Ok(0) => Ok(output.stdout),
        Ok(code) => Err(failure(WasmError::Exit(code).to_string())),
        Err(WasmError::Interrupted(error)) => Err(error),
        Err(error) => Err(failure(error.to_string())),
    }
}

/// Runs a filter module on a document and gives the changed document.
pub fn run_wasm_filter(
    wasm_bytes: &[u8],
    doc: &Pandoc,
    args: &[Text],
    env: &[(Text, Text)],
    limits: &WasmFilterLimits,
    context: &mut Context,
) -> Result<Pandoc> {
    let input = weavon_ast::json::to_json(doc).into_bytes();
    let output = run_wasm_filter_bytes(wasm_bytes, &input, args, env, limits, context)?;
    let name = args.first().map_or("wasm filter", Text::as_str);
    let text = std::str::from_utf8(&output).map_err(|_| Error::Filter {
        filter: name.into(),
        message: "the filter output is not valid UTF-8".into(),
    })?;
    weavon_ast::json::from_json_with_limit(text, context.limits.max_nesting_depth).map_err(
        |error| Error::Filter {
            filter: name.into(),
            message: error.to_string().into(),
        },
    )
}

#[cfg(test)]
mod tests;
