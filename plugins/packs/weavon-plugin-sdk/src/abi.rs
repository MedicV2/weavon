//! The imports of the module `weavon`. The host checks each pointer and
//! length against the linear memory, and a call that fails a check gives a
//! negative code and moves no byte.

use crate::MAX_READ;

#[allow(unsafe_code, reason = "declares the imports of the module weavon")]
#[link(wasm_import_module = "weavon")]
unsafe extern "C" {
    #[link_name = "input_size"]
    fn weavon_input_size() -> i64;
    #[link_name = "read_at"]
    fn weavon_read_at(offset: i64, ptr: *mut u8, len: i32) -> i32;
    #[link_name = "write"]
    fn weavon_write(ptr: *const u8, len: i32) -> i32;
}

#[allow(unsafe_code, reason = "calls an import of the module weavon")]
pub(crate) fn input_size() -> i64 {
    // SAFETY: the import takes no argument and touches no memory.
    unsafe { weavon_input_size() }
}

#[allow(unsafe_code, reason = "calls an import of the module weavon")]
pub(crate) fn read_at(offset: i64, buf: &mut [u8]) -> i32 {
    let len = buf.len().min(MAX_READ);
    // SAFETY: `buf` is valid for writes of `len` bytes, because `len` is at
    // most `buf.len()`, and the host writes at most `len` bytes at the
    // pointer. `MAX_READ` fits in an `i32`.
    unsafe { weavon_read_at(offset, buf.as_mut_ptr(), len as i32) }
}

#[allow(unsafe_code, reason = "calls an import of the module weavon")]
pub(crate) fn write(chunk: &[u8]) -> i32 {
    let Ok(len) = i32::try_from(chunk.len()) else {
        return -1;
    };
    // SAFETY: `chunk` is valid for reads of `len` bytes, because `len` is
    // `chunk.len()`, and the host reads at most `len` bytes at the pointer.
    unsafe { weavon_write(chunk.as_ptr(), len) }
}
