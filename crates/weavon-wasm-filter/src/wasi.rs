//! The WASI preview 1 host functions. Standard input is the input JSON,
//! standard output and standard error go to bounded buffers, and no host
//! file, directory, socket, clock or random source is reachable.

use weavon_ast::slicing::CopyExt as _;
use weavon_core::Text;

use crate::WasmError;
use crate::decode::{FuncType, Res, ValType};
use crate::exec::{Instance, slice, slice_mut};
use crate::plugin::PluginFn;

/// The WASI module name of preview 1.
const PREVIEW1: &str = "wasi_snapshot_preview1";
/// The largest standard error text that is kept. More text is dropped.
pub(crate) const MAX_STDERR: usize = 1 << 20;

const EACCES: u32 = 2;
const EBADF: u32 = 8;
const EINVAL: u32 = 28;
const ENOSYS: u32 = 52;

#[derive(Clone, Copy, Debug)]
pub(crate) enum HostFn {
    ArgsGet,
    ArgsSizesGet,
    EnvironGet,
    EnvironSizesGet,
    ClockResGet,
    ClockTimeGet,
    FdClose,
    FdFdstatGet,
    FdPrestatGet,
    FdPrestatDirName,
    FdRead,
    FdWrite,
    ProcExit,
    RandomGet,
    SchedYield,
    /// Any other preview 1 function: it removes its parameters and gives
    /// the error number.
    Deny {
        params: u32,
        errno: u32,
    },
    Plugin(PluginFn),
}

/// The state of the WASI functions.
pub(crate) struct Wasi<'a> {
    input: &'a [u8],
    read: usize,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    args: Vec<Vec<u8>>,
    env: Vec<Vec<u8>>,
    random: u64,
    max_stdout: usize,
}

impl<'a> Wasi<'a> {
    pub(crate) fn new(
        input: &'a [u8],
        args: &[Text],
        env: &[(Text, Text)],
        max_stdout: usize,
    ) -> Self {
        let terminated = |parts: &[&[u8]]| [parts, &[b"\0"]].concat().concat();
        Wasi {
            input,
            read: 0,
            stdout: Vec::new(),
            stderr: Vec::new(),
            args: args
                .iter()
                .map(|arg| terminated(&[arg.as_bytes()]))
                .collect(),
            env: env
                .iter()
                .map(|(name, value)| terminated(&[name.as_bytes(), b"=", value.as_bytes()]))
                .collect(),
            random: 0x9E37_79B9_7F4A_7C15,
            max_stdout,
        }
    }
}

/// Finds the host function of an import, and checks its type.
pub(crate) fn link(module: &str, name: &str, ty: &FuncType) -> Res<HostFn> {
    use ValType::{I32, I64};
    if module != PREVIEW1 {
        if module.starts_with("wasi") {
            return Err(WasmError::UnsupportedFeature(weavon_ast::join_text!(
                "the WASI interface ",
                module
            )));
        }
        return Err(WasmError::Link(weavon_ast::join_text!(
            "unknown import ",
            module,
            "::",
            name
        )));
    }
    let (host, params): (HostFn, &[ValType]) = weavon_ast::match_name! { name,
        "args_get" => (HostFn::ArgsGet, &[I32, I32]),
        "args_sizes_get" => (HostFn::ArgsSizesGet, &[I32, I32]),
        "environ_get" => (HostFn::EnvironGet, &[I32, I32]),
        "environ_sizes_get" => (HostFn::EnvironSizesGet, &[I32, I32]),
        "clock_res_get" => (HostFn::ClockResGet, &[I32, I32]),
        "clock_time_get" => (HostFn::ClockTimeGet, &[I32, I64, I32]),
        "fd_close" => (HostFn::FdClose, &[I32]),
        "fd_fdstat_get" => (HostFn::FdFdstatGet, &[I32, I32]),
        "fd_prestat_get" => (HostFn::FdPrestatGet, &[I32, I32]),
        "fd_prestat_dir_name" => (HostFn::FdPrestatDirName, &[I32, I32, I32]),
        "fd_read" => (HostFn::FdRead, &[I32, I32, I32, I32]),
        "fd_write" => (HostFn::FdWrite, &[I32, I32, I32, I32]),
        "random_get" => (HostFn::RandomGet, &[I32, I32]),
        "sched_yield" => (HostFn::SchedYield, &[]),
        "proc_exit" => {
            if ty.params != [I32] || !ty.results.is_empty() {
                return wrong_type(name);
            }
            return Ok(HostFn::ProcExit);
        },
        _ => {
            if ty.results != [I32] || ty.params.iter().any(|ty| ty.is_ref()) {
                return wrong_type(name);
            }
            let denied =
                name.starts_with("path_") || name.starts_with("sock_") || name == "fd_readdir";
            return Ok(HostFn::Deny {
                params: ty.params.len() as u32,
                errno: if denied { EACCES } else { ENOSYS },
            });
        }
    };
    if ty.params != params || ty.results != [I32] {
        return wrong_type(name);
    }
    Ok(host)
}

fn wrong_type<T>(name: &str) -> Res<T> {
    Err(WasmError::Link(weavon_ast::join_text!(
        "wrong type for ",
        PREVIEW1,
        "::",
        name
    )))
}

fn put(memory: &mut [u8], at: u64, bytes: &[u8]) -> Res<()> {
    slice_mut(memory, at, bytes.len() as u64)?.copy_all(bytes);
    Ok(())
}

fn get_u32(memory: &[u8], at: u64) -> Res<u32> {
    let mut word = [0u8; 4];
    word.copy_all(slice(memory, at, 4)?);
    Ok(u32::from_le_bytes(word))
}

/// Writes a list of NUL-terminated strings: the pointers at `pointers` and
/// the bytes at `buffer`.
fn put_list(memory: &mut [u8], list: &[Vec<u8>], pointers: u32, buffer: u32) -> Res<()> {
    let mut at = u64::from(buffer);
    for (index, item) in list.iter().enumerate() {
        let pointer = u64::from(pointers) + 4 * index as u64;
        put(memory, pointer, &(at as u32).to_le_bytes())?;
        put(memory, at, item)?;
        at += item.len() as u64;
    }
    Ok(())
}

fn put_sizes(memory: &mut [u8], list: &[Vec<u8>], count: u32, size: u32) -> Res<()> {
    let total: usize = list.iter().map(Vec::len).sum();
    put(memory, u64::from(count), &(list.len() as u32).to_le_bytes())?;
    put(memory, u64::from(size), &(total as u32).to_le_bytes())
}

impl Instance<'_> {
    /// Pops `N` `i32` operands and gives them in push order.
    fn params<const N: usize>(&mut self) -> [u32; N] {
        let mut out = [0u32; N];
        for slot in out.iter_mut().rev() {
            *slot = self.pop32();
        }
        out
    }

    /// Runs a host function on the operands of the stack.
    pub(crate) fn call_host(&mut self, host: HostFn) -> Res<()> {
        let errno = match host {
            HostFn::ArgsGet | HostFn::EnvironGet => {
                let [pointers, buffer] = self.params();
                let is_args = matches!(host, HostFn::ArgsGet);
                let list = if is_args {
                    &self.wasi.args
                } else {
                    &self.wasi.env
                };
                // One unit for each string and one for each 64 bytes.
                let bytes: u64 = list.iter().map(|item| item.len() as u64).sum();
                self.charge(list.len() as u64 + (bytes >> 6))?;
                let list = if is_args {
                    &self.wasi.args
                } else {
                    &self.wasi.env
                };
                put_list(&mut self.memory, list, pointers, buffer)?;
                0
            }
            HostFn::ArgsSizesGet | HostFn::EnvironSizesGet => {
                let [count, size] = self.params();
                let list = if matches!(host, HostFn::ArgsSizesGet) {
                    &self.wasi.args
                } else {
                    &self.wasi.env
                };
                put_sizes(&mut self.memory, list, count, size)?;
                0
            }
            HostFn::ClockResGet => {
                let [id, at] = self.params();
                if id > 3 {
                    EINVAL
                } else {
                    put(&mut self.memory, u64::from(at), &1u64.to_le_bytes())?;
                    0
                }
            }
            HostFn::ClockTimeGet => {
                let at = self.pop32();
                let _precision = self.pop();
                let id = self.pop32();
                if id > 3 {
                    EINVAL
                } else {
                    // Each clock gives the fuel used so far as nanoseconds:
                    // the value is the same in each run of the filter.
                    let time = self.limits.max_fuel - self.fuel;
                    put(&mut self.memory, u64::from(at), &time.to_le_bytes())?;
                    0
                }
            }
            HostFn::FdClose => {
                let [fd] = self.params();
                if fd <= 2 { 0 } else { EBADF }
            }
            HostFn::FdFdstatGet => {
                let [fd, at] = self.params();
                if fd > 2 {
                    EBADF
                } else {
                    // A character device; reading for fd 0, writing for 1 and 2.
                    let mut stat = [0u8; 24];
                    stat[0] = 2;
                    stat[8] = if fd == 0 { 2 } else { 64 };
                    put(&mut self.memory, u64::from(at), &stat)?;
                    0
                }
            }
            HostFn::FdPrestatGet => {
                let [_, _] = self.params();
                EBADF
            }
            HostFn::FdPrestatDirName => {
                let [_, _, _] = self.params();
                EBADF
            }
            HostFn::FdRead => {
                let [fd, iovs, count, nread] = self.params();
                if fd != 0 {
                    EBADF
                } else {
                    self.charge(u64::from(count))?;
                    let mut total = 0u32;
                    for index in 0..u64::from(count) {
                        let entry = u64::from(iovs) + 8 * index;
                        let buffer = get_u32(&self.memory, entry)?;
                        let len = get_u32(&self.memory, entry + 4)? as usize;
                        let input: &[u8] = self.wasi.input;
                        let rest = input.get(self.wasi.read..).unwrap_or_default();
                        let chunk = rest.get(..len.min(rest.len())).unwrap_or_default();
                        self.charge(chunk.len() as u64 >> 6)?;
                        put(&mut self.memory, u64::from(buffer), chunk)?;
                        self.wasi.read += chunk.len();
                        total += chunk.len() as u32;
                    }
                    put(&mut self.memory, u64::from(nread), &total.to_le_bytes())?;
                    0
                }
            }
            HostFn::FdWrite => {
                let [fd, iovs, count, nwritten] = self.params();
                if fd != 1 && fd != 2 {
                    EBADF
                } else {
                    self.charge(u64::from(count))?;
                    let mut total = 0u32;
                    for index in 0..u64::from(count) {
                        let entry = u64::from(iovs) + 8 * index;
                        let buffer = get_u32(&self.memory, entry)?;
                        let len = get_u32(&self.memory, entry + 4)?;
                        self.charge(u64::from(len) >> 6)?;
                        let bytes = slice(&self.memory, u64::from(buffer), u64::from(len))?;
                        if fd == 1 {
                            if self.wasi.stdout.len() + bytes.len() > self.wasi.max_stdout {
                                return Err(crate::limit_error(
                                    "the filter output size in bytes",
                                    self.wasi.max_stdout as u64,
                                ));
                            }
                            self.wasi.stdout.extend_from_slice(bytes);
                        } else {
                            let room = MAX_STDERR.saturating_sub(self.wasi.stderr.len());
                            let kept = bytes.get(..room.min(bytes.len())).unwrap_or_default();
                            self.wasi.stderr.extend_from_slice(kept);
                        }
                        total = total.wrapping_add(len);
                    }
                    put(&mut self.memory, u64::from(nwritten), &total.to_le_bytes())?;
                    0
                }
            }
            HostFn::ProcExit => {
                let [code] = self.params();
                return Err(WasmError::Exit(code as i32));
            }
            HostFn::RandomGet => {
                let [buffer, len] = self.params();
                self.charge(u64::from(len) >> 6)?;
                let mut state = self.wasi.random;
                for byte in slice_mut(&mut self.memory, u64::from(buffer), u64::from(len))? {
                    // xorshift64*: a fixed sequence, not a host random source.
                    state ^= state >> 12;
                    state ^= state << 25;
                    state ^= state >> 27;
                    *byte = (state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 56) as u8;
                }
                self.wasi.random = state;
                0
            }
            HostFn::SchedYield => 0,
            HostFn::Deny { params, errno } => {
                for _ in 0..params {
                    self.pop();
                }
                errno
            }
            HostFn::Plugin(function) => return self.call_plugin(function),
        };
        self.push(u64::from(errno));
        Ok(())
    }
}
