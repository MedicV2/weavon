//! Safe wrappers of the WebAssembly plugin interface `weavon-plugin-1`
//! (`docs/adr/0013-pack-signatures.md`).
//!
//! A plugin is a `cdylib` for `wasm32-unknown-unknown`. It has one entry
//! function of type [`Entry`] and exports it with [`export_plugin!`]. The
//! entry reads the input at offsets through [`Input`] and writes the output
//! through [`Output`]. A [`Failure`] becomes the status of
//! `weavon_plugin_run`, and the success status is 0.
//!
//! Outside WebAssembly, [`run_on_bytes`] runs an entry on bytes in memory,
//! with the same status rules, so the tests of a plugin run natively.
//!
//! ```
//! use std::io::Write;
//! use weavon_plugin_sdk::{Failure, Input, Output};
//!
//! fn run(input: &Input, output: &mut Output) -> Result<(), Failure> {
//!     let head = input.read_slice_at(0, 4, 4).map_err(|_| Failure::Malformed)?;
//!     output.write_all(&head).map_err(|_| Failure::Output)
//! }
//!
//! weavon_plugin_sdk::export_plugin!(run);
//!
//! let done = weavon_plugin_sdk::run_on_bytes(run, b"abcdef");
//! assert_eq!((done.status, done.output.as_slice()), (0, &b"abcd"[..]));
//! assert_eq!(weavon_plugin_sdk::run_on_bytes(run, b"ab").status, 2);
//! ```

#[cfg(target_arch = "wasm32")]
mod abi;

use std::fmt;
use std::io;

/// The largest number of bytes of one `read_at` call of the host. It is
/// below the read limit of `PluginLimits::restricted` of
/// `weavon-wasm-filter`, so a read never fails for its size.
pub const MAX_READ: usize = 64 << 10;

const OUTPUT_BUFFER: usize = 32 << 10;

/// The entry function of a plugin.
pub type Entry = fn(&Input, &mut Output) -> Result<(), Failure>;

/// The reason that a plugin stops without output. [`Failure::status`] is
/// the status of `weavon_plugin_run`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[repr(i32)]
pub enum Failure {
    /// The input is in no format of the plugin.
    UnknownFormat = 1,
    /// The input breaks a rule of its format.
    Malformed = 2,
    /// The input passes a limit of the plugin.
    Limit = 3,
    /// A read of the input failed.
    Input = 4,
    /// A write of the output failed.
    Output = 5,
    /// The input is encrypted, for example with DRM, and the plugin has no
    /// key.
    Encrypted = 6,
}

impl Failure {
    /// Returns the status of `weavon_plugin_run` for the failure.
    pub const fn status(self) -> i32 {
        self as i32
    }
}

/// An error of a read of the input or a write of the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Error {
    /// The host refused a negative offset or length (code -1).
    InvalidArgument,
    /// The host refused a read that is larger than its read limit (code -2).
    ReadLimit,
    /// The host found a buffer outside the linear memory (code -3).
    MemoryBounds,
    /// The input source of the host failed (code -4).
    Io,
    /// The write would take the output above the output limit (code -5).
    OutputLimit,
    /// The host gave a negative code that the interface does not name.
    Host(i32),
    /// The input ends before the end of the requested range.
    UnexpectedEof,
    /// A read asked for more bytes than its cap.
    TooLarge {
        /// The requested number of bytes.
        len: u64,
        /// The cap of the read.
        cap: u64,
    },
}

impl Error {
    #[cfg(target_arch = "wasm32")]
    fn from_code(code: i32) -> Self {
        match code {
            -1 => Error::InvalidArgument,
            -2 => Error::ReadLimit,
            -3 => Error::MemoryBounds,
            -4 => Error::Io,
            -5 => Error::OutputLimit,
            other => Error::Host(other),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidArgument => f.write_str("the host refused a negative offset or length"),
            Error::ReadLimit => f.write_str("the read is larger than the read limit of the host"),
            Error::MemoryBounds => f.write_str("the buffer is outside the linear memory"),
            Error::Io => f.write_str("the input source of the host failed"),
            Error::OutputLimit => f.write_str("the output reached the output limit of the host"),
            Error::Host(code) => write!(f, "the host gave the unknown code {code}"),
            Error::UnexpectedEof => f.write_str("the input ends before the requested range"),
            Error::TooLarge { len, cap } => {
                write!(
                    f,
                    "a read of {len} bytes is larger than its cap of {cap} bytes"
                )
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<Error> for io::Error {
    fn from(error: Error) -> Self {
        let kind = match error {
            Error::UnexpectedEof => io::ErrorKind::UnexpectedEof,
            _ => io::ErrorKind::Other,
        };
        io::Error::new(kind, error)
    }
}

/// The input of the plugin. Each read copies bytes from the host at an
/// offset, so the memory of the plugin does not depend on the input size.
#[derive(Debug)]
pub struct Input {
    len: u64,
    #[cfg(not(target_arch = "wasm32"))]
    bytes: Vec<u8>,
}

impl Input {
    #[cfg(target_arch = "wasm32")]
    fn from_host() -> Self {
        Input {
            len: u64::try_from(abi::input_size()).unwrap_or(0),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn from_bytes(bytes: Vec<u8>) -> Self {
        Input {
            len: bytes.len() as u64,
            bytes,
        }
    }

    /// Returns the size of the input in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Returns `true` when the input has no byte.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Reads bytes from `offset` into `buf`, at most [`MAX_READ`], and
    /// returns their number. The number is 0 at or after the end of the
    /// input.
    ///
    /// # Errors
    ///
    /// The error that the host gives.
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, Error> {
        let len = buf.len().min(MAX_READ);
        let buf = buf.get_mut(..len).unwrap_or_default();
        if offset >= self.len || buf.is_empty() {
            return Ok(0);
        }
        self.read_chunk(offset, buf)
    }

    #[cfg(target_arch = "wasm32")]
    fn read_chunk(&self, offset: u64, buf: &mut [u8]) -> Result<usize, Error> {
        let offset = i64::try_from(offset).map_err(|_| Error::InvalidArgument)?;
        let count = abi::read_at(offset, buf);
        usize::try_from(count).map_err(|_| Error::from_code(count))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn read_chunk(&self, offset: u64, buf: &mut [u8]) -> Result<usize, Error> {
        let rest = usize::try_from(offset)
            .ok()
            .and_then(|start| self.bytes.get(start..))
            .unwrap_or_default();
        let count = rest.len().min(buf.len());
        buf[..count].copy_from_slice(&rest[..count]);
        Ok(count)
    }

    /// Fills `buf` with the bytes from `offset`.
    ///
    /// # Errors
    ///
    /// [`Error::UnexpectedEof`] when the input ends before `buf` is full,
    /// and the error that the host gives.
    pub fn read_exact_at(&self, mut offset: u64, mut buf: &mut [u8]) -> Result<(), Error> {
        while !buf.is_empty() {
            let count = self.read_at(offset, buf)?;
            if count == 0 {
                return Err(Error::UnexpectedEof);
            }
            buf = buf.get_mut(count..).unwrap_or_default();
            offset = offset.saturating_add(count as u64);
        }
        Ok(())
    }

    /// Returns the `len` bytes from `offset`. The read checks `len` against
    /// `cap` and the input size before it allocates memory.
    ///
    /// # Errors
    ///
    /// [`Error::TooLarge`] when `len` is larger than `cap`,
    /// [`Error::UnexpectedEof`] when the input ends before `offset + len`,
    /// and the error that the host gives.
    pub fn read_slice_at(&self, offset: u64, len: u64, cap: u64) -> Result<Vec<u8>, Error> {
        if len > cap {
            return Err(Error::TooLarge { len, cap });
        }
        if offset.checked_add(len).is_none_or(|end| end > self.len) {
            return Err(Error::UnexpectedEof);
        }
        let size = usize::try_from(len).map_err(|_| Error::TooLarge { len, cap })?;
        let mut bytes = vec![0; size];
        self.read_exact_at(offset, &mut bytes)?;
        Ok(bytes)
    }
}

/// The output of the plugin. It keeps up to `OUTPUT_BUFFER` bytes and gives
/// them to the host in one `write` call. The entry wrapper sends the rest
/// when the entry succeeds, and drops it when the entry fails.
#[derive(Debug, Default)]
pub struct Output {
    buffer: Vec<u8>,
    #[cfg(not(target_arch = "wasm32"))]
    sink: Vec<u8>,
}

impl Output {
    fn send(&mut self, mut bytes: &[u8]) -> Result<(), Error> {
        while !bytes.is_empty() {
            let (chunk, rest) = bytes.split_at(bytes.len().min(i32::MAX as usize));
            self.send_chunk(chunk)?;
            bytes = rest;
        }
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    fn send_chunk(&mut self, chunk: &[u8]) -> Result<(), Error> {
        match abi::write(chunk) {
            0 => Ok(()),
            code => Err(Error::from_code(code)),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn send_chunk(&mut self, chunk: &[u8]) -> Result<(), Error> {
        self.sink.extend_from_slice(chunk);
        Ok(())
    }

    fn send_buffer(&mut self) -> Result<(), Error> {
        let buffer = std::mem::take(&mut self.buffer);
        let sent = self.send(&buffer);
        self.buffer = buffer;
        self.buffer.clear();
        sent
    }
}

impl io::Write for Output {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.buffer.len() + data.len() > OUTPUT_BUFFER {
            self.send_buffer()?;
        }
        if data.len() >= OUTPUT_BUFFER {
            self.send(data)?;
        } else {
            self.buffer.extend_from_slice(data);
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(self.send_buffer()?)
    }
}

fn run_with(entry: Entry, input: &Input, output: &mut Output) -> i32 {
    let result =
        entry(input, output).and_then(|()| io::Write::flush(output).map_err(|_| Failure::Output));
    result.map_or_else(Failure::status, |()| 0)
}

#[doc(hidden)]
#[cfg(target_arch = "wasm32")]
pub fn __run(entry: Entry) -> i32 {
    run_with(entry, &Input::from_host(), &mut Output::default())
}

/// Exports `entry`, a function of type [`Entry`], as `weavon_plugin_run`
/// on `wasm32`. On other targets the macro adds nothing.
#[macro_export]
macro_rules! export_plugin {
    ($entry:path) => {
        /// The entry point of the plugin interface `weavon-plugin-1`. The
        /// host calls it once.
        #[cfg(target_arch = "wasm32")]
        // SAFETY: `weavon_plugin_run` is the one export that the interface
        // names, and no other item of a plugin module has the name.
        #[unsafe(no_mangle)]
        pub extern "C" fn weavon_plugin_run() -> i32 {
            $crate::__run($entry)
        }
    };
}

/// The status and the output of an entry run by [`run_on_bytes`].
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostRun {
    /// The status that `weavon_plugin_run` gives: 0 for success, or
    /// [`Failure::status`].
    pub status: i32,
    /// The bytes that the host got before the entry stopped.
    pub output: Vec<u8>,
}

/// Runs `entry` on `input` in memory, with the status rules of
/// `weavon_plugin_run`.
#[cfg(not(target_arch = "wasm32"))]
pub fn run_on_bytes(entry: Entry, input: &[u8]) -> HostRun {
    let mut output = Output::default();
    let status = run_with(entry, &Input::from_bytes(input.to_vec()), &mut output);
    HostRun {
        status,
        output: output.sink,
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
