use std::fmt;
use std::io;
use std::ops::Range;

use weavon_core::byte_source::ByteSource;
use weavon_core::{Context, ConversionLimits};

use crate::decode::{self, FuncType, Res, ValType};
use crate::exec::{Instance, PAGE, trap};
use crate::wasi::HostFn;
use crate::{Poller, WasmError, WasmFilterLimits, limit_error, validate};

const MODULE: &str = "weavon";

/// The limits of one plugin run.
///
/// [`PluginLimits::default`] has the interpreter limits of
/// [`WasmFilterLimits::default`]. [`PluginLimits::restricted`] has lower
/// limits for a sandboxed run, and [`PluginLimits::for_context`] selects one
/// of the two for a [`Context`]. `for_context` and
/// `PluginLimits::from(conversion_limits)` also apply the output limit of a
/// conversion when it is lower.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PluginLimits {
    /// The largest module size in bytes.
    pub max_module_bytes: usize,
    /// The largest fuel use. Each executed instruction uses one unit, each
    /// byte that `read_at` copies uses [`PluginLimits::fuel_per_read_byte`]
    /// units, and the fuel of a `write` of `len` bytes is `len >> 6`.
    pub max_fuel: u64,
    /// The fuel units of each byte that `read_at` copies.
    pub fuel_per_read_byte: u64,
    /// The largest linear memory in bytes.
    pub max_memory_bytes: usize,
    /// The largest `len` of one `read_at` call. A larger `len` gives
    /// [`PluginErrorCode::ReadLimit`] and reads no byte.
    pub max_read_chunk: usize,
    /// The largest number of bytes of all `write` calls together.
    pub max_output_bytes: usize,
    /// The largest number of active function calls.
    pub max_call_depth: u32,
    /// The largest number of values (locals and operands) of all active
    /// calls.
    pub max_value_stack: u32,
    /// The largest number of elements of all tables together.
    pub max_table_elements: u32,
}

impl Default for PluginLimits {
    fn default() -> Self {
        let filter = WasmFilterLimits::default();
        PluginLimits {
            max_module_bytes: filter.max_module_bytes,
            max_fuel: filter.max_fuel,
            fuel_per_read_byte: 1,
            max_memory_bytes: usize::try_from(filter.max_memory_bytes).unwrap_or(usize::MAX),
            max_read_chunk: 1 << 20,
            max_output_bytes: usize::try_from(filter.max_output_bytes).unwrap_or(usize::MAX),
            max_call_depth: filter.max_call_depth,
            max_value_stack: filter.max_value_stack,
            max_table_elements: filter.max_table_elements,
        }
    }
}

impl From<ConversionLimits> for PluginLimits {
    fn from(conversion: ConversionLimits) -> Self {
        PluginLimits::default().with_max_output_size(conversion.limits.max_output_size)
    }
}

impl PluginLimits {
    /// Returns the limits of a sandboxed run, by `docs/adr/0004-seams.md`.
    /// The module size, fuel, memory, read chunk and output limits are lower
    /// than the limits of [`PluginLimits::default`]. The other limits are
    /// the same.
    pub fn restricted() -> Self {
        PluginLimits {
            max_module_bytes: 8 << 20,
            max_fuel: 25_000_000,
            max_memory_bytes: 16 << 20,
            max_read_chunk: 512 << 10,
            max_output_bytes: 32 << 20,
            ..PluginLimits::default()
        }
    }

    /// Returns [`PluginLimits::restricted`] when the host of `context` is in
    /// sandbox mode or `context.limits` is restricted
    /// ([`Limits::is_restricted`](weavon_core::Limits::is_restricted)), and
    /// [`PluginLimits::default`] otherwise. The output limit of `context`
    /// also applies when it is lower.
    pub fn for_context(context: &Context) -> Self {
        let limits = if context.is_sandboxed() || context.limits.is_restricted() {
            PluginLimits::restricted()
        } else {
            PluginLimits::default()
        };
        limits.with_max_output_size(context.limits.max_output_size)
    }

    fn with_max_output_size(self, max_output_size: u64) -> Self {
        let max_output = usize::try_from(max_output_size).unwrap_or(usize::MAX);
        PluginLimits {
            max_output_bytes: self.max_output_bytes.min(max_output),
            ..self
        }
    }

    fn interpreter(&self) -> WasmFilterLimits {
        WasmFilterLimits {
            max_module_bytes: self.max_module_bytes,
            max_fuel: self.max_fuel,
            max_memory_bytes: self.max_memory_bytes as u64,
            max_call_depth: self.max_call_depth,
            max_value_stack: self.max_value_stack,
            max_table_elements: self.max_table_elements,
            max_output_bytes: self.max_output_bytes as u64,
        }
    }
}

/// A negative result of `read_at` or `write`. A failed check moves no
/// byte. After [`PluginErrorCode::Io`], the buffer content is not specified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[repr(i32)]
pub enum PluginErrorCode {
    /// The offset or the length is negative.
    InvalidArgument = -1,
    /// The `read_at` length is larger than [`PluginLimits::max_read_chunk`].
    ReadLimit = -2,
    /// The range `ptr..ptr + len` is not inside the linear memory.
    MemoryBounds = -3,
    /// The input source could not read the bytes.
    Io = -4,
    /// The write would take the output above
    /// [`PluginLimits::max_output_bytes`].
    OutputLimit = -5,
}

impl PluginErrorCode {
    /// Returns the value that the host function gives to the plugin.
    pub const fn code(self) -> i32 {
        self as i32
    }
}

/// The counts of a plugin run that succeeded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PluginStats {
    /// The bytes that `read_at` copied.
    pub bytes_read: u64,
    /// The bytes that `write` added to the output.
    pub bytes_written: u64,
    /// The fuel units that the run used.
    pub fuel_used: u64,
}

/// An error of a plugin run.
#[derive(Debug)]
#[non_exhaustive]
pub enum PluginError {
    /// The module is not a `weavon-plugin-1` module. The error is
    /// [`WasmError::Link`] for an import that the interface does not have,
    /// [`WasmError::Abi`] for a missing or wrongly typed export, or the
    /// decoding or validation error.
    InvalidModule(WasmError),
    /// The input has more bytes than `i64::MAX`, the largest size that
    /// `input_size` can give.
    InputTooLarge(u64),
    /// The plugin used all of its fuel.
    OutOfFuel,
    /// The initial memory is larger than [`PluginLimits::max_memory_bytes`],
    /// or the plugin stopped at `unreachable` after a `memory.grow` failed
    /// at that limit or for lack of host memory, with no successful
    /// `memory.grow` after it.
    MemoryLimit,
    /// The plugin reached another sandbox limit, for example the module
    /// size, the call depth or the value stack.
    Limit(String),
    /// The plugin stopped with a trap.
    Trap(String),
    /// The output writer failed.
    Io(io::Error),
    /// `weavon_plugin_run` gave this status, which is not 0.
    PluginReturned(i32),
    /// The cancel token or the deadline of the [`Context`] stopped the run.
    /// The error is [`Error::Cancelled`](weavon_core::Error::Cancelled) or
    /// [`Error::Timeout`](weavon_core::Error::Timeout).
    Interrupted(weavon_core::Error),
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PluginError::InvalidModule(error) => write!(f, "not a weavon-plugin-1 module: {error}"),
            PluginError::InputTooLarge(len) => {
                write!(
                    f,
                    "the plugin input of {len} bytes is larger than {}",
                    i64::MAX
                )
            }
            PluginError::OutOfFuel => f.write_str("the plugin used all of its fuel"),
            PluginError::MemoryLimit => f.write_str("the plugin memory reached its limit"),
            PluginError::Limit(message) => write!(f, "plugin sandbox limit: {message}"),
            PluginError::Trap(message) => write!(f, "plugin trap: {message}"),
            PluginError::Io(error) => write!(f, "the plugin output failed: {error}"),
            PluginError::PluginReturned(code) => write!(f, "the plugin returned status {code}"),
            PluginError::Interrupted(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for PluginError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PluginError::InvalidModule(error) => Some(error),
            PluginError::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl PluginError {
    fn from_wasm(error: WasmError) -> Self {
        match error {
            WasmError::Trap(message) => PluginError::Trap(message),
            WasmError::Limit(message) => PluginError::Limit(message),
            WasmError::Interrupted(error) => PluginError::Interrupted(error),
            other => PluginError::InvalidModule(other),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum PluginFn {
    InputSize,
    ReadAt,
    Write,
}

pub(crate) fn link(module: &str, name: &str, ty: &FuncType) -> Res<HostFn> {
    use ValType::{I32, I64};
    if module != MODULE {
        return Err(WasmError::Link(format!(
            "a plugin imports only from the module {MODULE}, not {module}::{name}"
        )));
    }
    let (function, params, result): (PluginFn, &[ValType], ValType) = weavon_ast::match_name! { name,
        "input_size" => (PluginFn::InputSize, &[], I64),
        "read_at" => (PluginFn::ReadAt, &[I64, I32, I32], I32),
        "write" => (PluginFn::Write, &[I32, I32], I32),
        _ => return Err(WasmError::Link(format!("unknown import {MODULE}::{name}"))),
    };
    if ty.params != params || ty.results != [result] {
        return Err(WasmError::Link(weavon_ast::join_text!(
            "wrong type for ",
            MODULE,
            "::",
            name
        )));
    }
    Ok(HostFn::Plugin(function))
}

pub(crate) struct PluginIo<'a> {
    source: &'a dyn ByteSource,
    size: i64,
    out: &'a mut dyn io::Write,
    limits: PluginLimits,
    bytes_read: u64,
    bytes_written: u64,
    writer_error: Option<io::Error>,
}

fn memory_range(ptr: u32, len: usize, memory_len: usize) -> Result<Range<usize>, PluginErrorCode> {
    let start = usize::try_from(ptr).map_err(|_| PluginErrorCode::MemoryBounds)?;
    match start.checked_add(len) {
        Some(end) if end <= memory_len => Ok(start..end),
        _ => Err(PluginErrorCode::MemoryBounds),
    }
}

impl PluginIo<'_> {
    fn check_read(
        &self,
        offset: i64,
        ptr: u32,
        len: i32,
        memory_len: usize,
    ) -> Result<(u64, Range<usize>), PluginErrorCode> {
        let (Ok(start), Ok(len)) = (u64::try_from(offset), usize::try_from(len)) else {
            return Err(PluginErrorCode::InvalidArgument);
        };
        if len > self.limits.max_read_chunk {
            return Err(PluginErrorCode::ReadLimit);
        }
        let range = memory_range(ptr, len, memory_len)?;
        let rest = u64::try_from(self.size - offset).unwrap_or(0);
        let count = usize::try_from(rest).map_or(len, |rest| rest.min(len));
        Ok((start, range.start..range.start + count))
    }

    fn check_write(
        &self,
        ptr: u32,
        len: i32,
        memory_len: usize,
    ) -> Result<Range<usize>, PluginErrorCode> {
        let len = usize::try_from(len).map_err(|_| PluginErrorCode::InvalidArgument)?;
        let range = memory_range(ptr, len, memory_len)?;
        let total = self.bytes_written.checked_add(len as u64);
        if total.is_none_or(|total| total > self.limits.max_output_bytes as u64) {
            return Err(PluginErrorCode::OutputLimit);
        }
        Ok(range)
    }

    fn read_cost(&self, bytes: usize) -> u64 {
        (bytes as u64).saturating_mul(self.limits.fuel_per_read_byte)
    }
}

impl<'m> Instance<'m> {
    fn plugin_parts(&mut self) -> Res<(&mut PluginIo<'m>, &mut Vec<u8>)> {
        match &mut self.plugin {
            Some(io) => Ok((io, &mut self.memory)),
            None => Err(trap("unknown function")),
        }
    }

    pub(crate) fn call_plugin(&mut self, function: PluginFn) -> Res<()> {
        let result = match function {
            PluginFn::InputSize => {
                let size = self.plugin_parts()?.0.size;
                self.push(size as u64);
                return Ok(());
            }
            PluginFn::ReadAt => {
                let len = self.pop32() as i32;
                let ptr = self.pop32();
                let offset = self.pop() as i64;
                self.read_at(offset, ptr, len)?
            }
            PluginFn::Write => {
                let len = self.pop32() as i32;
                let ptr = self.pop32();
                self.write(ptr, len)?
            }
        };
        let value = result.unwrap_or_else(PluginErrorCode::code);
        self.push(u64::from(value as u32));
        Ok(())
    }

    fn read_at(&mut self, offset: i64, ptr: u32, len: i32) -> Res<Result<i32, PluginErrorCode>> {
        let (io, memory) = self.plugin_parts()?;
        let (offset, range) = match io.check_read(offset, ptr, len, memory.len()) {
            Ok(checked) => checked,
            Err(code) => return Ok(Err(code)),
        };
        if range.is_empty() {
            return Ok(Ok(0));
        }
        let cost = io.read_cost(range.len());
        self.charge(cost)?;
        let result = loop {
            let (io, memory) = self.plugin_parts()?;
            let buffer = memory.get_mut(range.clone()).unwrap_or_default();
            match io.source.read_at(offset, buffer) {
                Ok(count) if count <= buffer.len() => break Ok(count),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => self.charge(1)?,
                _ => break Err(PluginErrorCode::Io),
            }
        };
        let (io, _) = self.plugin_parts()?;
        let copied = result.unwrap_or(0);
        io.bytes_read = io.bytes_read.saturating_add(copied as u64);
        let refund = cost - io.read_cost(copied);
        self.fuel += refund;
        Ok(result.map(|count| count as i32))
    }

    fn write(&mut self, ptr: u32, len: i32) -> Res<Result<i32, PluginErrorCode>> {
        let (io, memory) = self.plugin_parts()?;
        let range = match io.check_write(ptr, len, memory.len()) {
            Ok(range) => range,
            Err(code) => return Ok(Err(code)),
        };
        self.charge(range.len() as u64 >> 6)?;
        let (io, memory) = self.plugin_parts()?;
        let bytes = memory.get(range).unwrap_or_default();
        if let Err(error) = io.out.write_all(bytes) {
            io.writer_error = Some(error);
            return Err(trap("the output writer failed"));
        }
        io.bytes_written += bytes.len() as u64;
        Ok(Ok(0))
    }
}

fn check_module(module: &decode::Module<'_>, limits: &PluginLimits) -> Result<u32, PluginError> {
    for (index, import) in module.imports.iter().enumerate() {
        link(import.module, import.name, module.func_type(index as u32))
            .map_err(PluginError::InvalidModule)?;
    }
    let abi = |message: &str| PluginError::InvalidModule(WasmError::Abi(message.into()));
    let memory = module
        .exports
        .iter()
        .any(|export| export.kind == 2 && export.name == "memory");
    if !memory {
        return Err(abi("a plugin must export its memory as memory"));
    }
    let Some(run) = module.export_func("weavon_plugin_run") else {
        return Err(abi("a plugin must export weavon_plugin_run"));
    };
    let ty = module.func_type(run);
    if !ty.params.is_empty() || ty.results != [ValType::I32] {
        return Err(abi("weavon_plugin_run must have type [] -> [i32]"));
    }
    let initial = module
        .memory
        .as_ref()
        .map_or(0, |memory| u64::from(memory.min) * PAGE);
    if initial > limits.max_memory_bytes as u64 {
        return Err(PluginError::MemoryLimit);
    }
    Ok(run)
}

/// Runs a `weavon-plugin-1` module on `source` and gives its output.
///
/// # Errors
///
/// As for [`run_plugin_to_writer`]. [`PluginError::Io`] does not occur.
pub fn run_plugin(
    wasm: &[u8],
    source: &dyn ByteSource,
    limits: &PluginLimits,
) -> Result<Vec<u8>, PluginError> {
    let mut output = Vec::new();
    run_plugin_to_writer(wasm, source, &mut output, limits)?;
    Ok(output)
}

/// Runs a `weavon-plugin-1` module on `source` as [`run_plugin`] does, and
/// stops it when the cancel token or the deadline of `context` stops the
/// conversion.
///
/// # Errors
///
/// As for [`run_plugin_to_writer_with_context`]. [`PluginError::Io`] does
/// not occur.
pub fn run_plugin_with_context(
    wasm: &[u8],
    source: &dyn ByteSource,
    limits: &PluginLimits,
    context: &Context,
) -> Result<Vec<u8>, PluginError> {
    let mut output = Vec::new();
    run_plugin_to_writer_with_context(wasm, source, &mut output, limits, context)?;
    Ok(output)
}

/// Runs a `weavon-plugin-1` module on `source`. Each `write` call of the
/// plugin goes to `out` at once.
///
/// # Errors
///
/// [`PluginError::InvalidModule`] before the plugin runs, when the module
/// is not valid, imports a function outside the interface, or does not
/// export `memory` and `weavon_plugin_run`. [`PluginError::MemoryLimit`]
/// before the plugin runs, when the module has none of these faults but its
/// initial memory is larger than [`PluginLimits::max_memory_bytes`].
/// [`PluginError::PluginReturned`] when `weavon_plugin_run` gives a status
/// other than 0. The other errors name the limit, the trap or the output
/// failure that stopped the run.
pub fn run_plugin_to_writer(
    wasm: &[u8],
    source: &dyn ByteSource,
    out: &mut dyn io::Write,
    limits: &PluginLimits,
) -> Result<PluginStats, PluginError> {
    run_with_poller(wasm, source, out, limits, Poller::unbounded())
}

/// Runs a `weavon-plugin-1` module on `source` as [`run_plugin_to_writer`]
/// does, and checks the cancel token and the deadline of `context`. The
/// checks come before the decoding, during the decoding and the
/// validation, and during the run at the fuel interval of the
/// [sandbox](crate#sandbox), also inside `read_at` and `write`. The run
/// uses `limits` and no limit of `context`.
/// [`PluginLimits::for_context`] gives the limits that follow `context`.
///
/// # Errors
///
/// As for [`run_plugin_to_writer`], and [`PluginError::Interrupted`] when
/// the cancel token or the deadline stops the run.
pub fn run_plugin_to_writer_with_context(
    wasm: &[u8],
    source: &dyn ByteSource,
    out: &mut dyn io::Write,
    limits: &PluginLimits,
    context: &Context,
) -> Result<PluginStats, PluginError> {
    run_with_poller(wasm, source, out, limits, Poller::new(context))
}

fn run_with_poller(
    wasm: &[u8],
    source: &dyn ByteSource,
    out: &mut dyn io::Write,
    limits: &PluginLimits,
    mut poller: Poller,
) -> Result<PluginStats, PluginError> {
    let len = source.len();
    let size = i64::try_from(len).map_err(|_| PluginError::InputTooLarge(len))?;
    if wasm.len() > limits.max_module_bytes {
        return Err(PluginError::from_wasm(limit_error(
            "the module size in bytes",
            limits.max_module_bytes as u64,
        )));
    }
    poller.tick(0).map_err(PluginError::from_wasm)?;
    let module = decode::parse(wasm, &mut poller).map_err(PluginError::from_wasm)?;
    let codes = validate::compile(&module, &mut poller).map_err(PluginError::from_wasm)?;
    let run = check_module(&module, limits)?;
    let io = PluginIo {
        source,
        size,
        out,
        limits: *limits,
        bytes_read: 0,
        bytes_written: 0,
        writer_error: None,
    };
    let mut instance = Instance::with_plugin(&module, &codes, &limits.interpreter(), io, poller)
        .map_err(PluginError::from_wasm)?;
    let result = instance
        .initialize()
        .and_then(|()| instance.invoke(run, &[]));
    let fuel = instance.fuel;
    let fuel_exhausted = instance.fuel_exhausted;
    let memory_limit_hit = instance.memory_limit_hit;
    let (io, _) = instance.plugin_parts().map_err(PluginError::from_wasm)?;
    let values = result.map_err(|error| match io.writer_error.take() {
        Some(failure) => PluginError::Io(failure),
        None if fuel_exhausted => PluginError::OutOfFuel,
        None if memory_limit_hit && matches!(&error, WasmError::Trap(m) if m == "unreachable") => {
            PluginError::MemoryLimit
        }
        None => PluginError::from_wasm(error),
    })?;
    match values.first().copied().unwrap_or(0) as u32 as i32 {
        0 => Ok(PluginStats {
            bytes_read: io.bytes_read,
            bytes_written: io.bytes_written,
            fuel_used: limits.max_fuel - fuel,
        }),
        status => Err(PluginError::PluginReturned(status)),
    }
}
