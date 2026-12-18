//! Random-access reads of the bytes of an input.
//!
//! A [`ByteSource`] reads bytes at an offset, so a reader can take one
//! window of a large file at a time. [`SliceSource`] reads bytes in memory,
//! `FileByteSource` reads a regular file on Unix and Windows, and
//! [`BoundedByteSource`] stops the reads of a source after a number of bytes.

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};

/// Bytes that a reader can read at each offset, from more than one thread.
pub trait ByteSource: Send + Sync {
    /// Returns the number of bytes.
    fn len(&self) -> u64;

    /// Returns `true` when the source has no byte.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Reads bytes from `offset` into `buf`, and returns the number of bytes
    /// that it read. The number is 0 when `offset` is at or after the end,
    /// and can be smaller than `buf.len()` before the end.
    ///
    /// # Errors
    ///
    /// The read fails, for example because of an input or output error.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize>;

    /// Fills `buf` with the bytes from `offset`.
    ///
    /// # Errors
    ///
    /// [`io::ErrorKind::UnexpectedEof`] when the source ends before `buf` is
    /// full, or the error of [`ByteSource::read_at`].
    fn read_exact_at(&self, mut offset: u64, mut buf: &mut [u8]) -> io::Result<()> {
        while !buf.is_empty() {
            let count = match self.read_at(offset, buf) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        weavon_ast::join_text!("the source ends before offset ", offset),
                    ));
                }
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            buf = std::mem::take(&mut buf).get_mut(count..).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the source read more bytes than the buffer holds",
                )
            })?;
            offset = offset.saturating_add(count as u64);
        }
        Ok(())
    }
}

/// Bytes in memory, for example a `&[u8]`, a `Vec<u8>` or an `Arc<[u8]>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SliceSource<B>(pub B);

impl<B: AsRef<[u8]> + Send + Sync> ByteSource for SliceSource<B> {
    fn len(&self) -> u64 {
        self.0.as_ref().len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let rest = usize::try_from(offset)
            .ok()
            .and_then(|start| self.0.as_ref().get(start..))
            .unwrap_or_default();
        let count = rest.len().min(buf.len());
        buf[..count].copy_from_slice(&rest[..count]);
        Ok(count)
    }
}

#[cfg(any(unix, windows))]
pub use crate::context::FileByteSource;

/// A source that refuses each read after it gave `budget` bytes in all.
///
/// A read that would go past the budget fails with
/// [`io::ErrorKind::QuotaExceeded`] and reads nothing. A read at the end of
/// the source costs nothing.
#[derive(Debug)]
pub struct BoundedByteSource<S> {
    inner: S,
    budget: u64,
    used: AtomicU64,
}

impl<S> BoundedByteSource<S> {
    /// Returns `inner` with a budget of `budget` bytes.
    pub fn new(inner: S, budget: u64) -> Self {
        BoundedByteSource {
            inner,
            budget,
            used: AtomicU64::new(0),
        }
    }

    /// Returns the number of bytes that the reads can still take.
    pub fn remaining(&self) -> u64 {
        self.budget
            .saturating_sub(self.used.load(Ordering::Acquire))
    }

    /// Returns the source with no budget.
    pub fn into_inner(self) -> S {
        self.inner
    }
}

impl<S: ByteSource> ByteSource for BoundedByteSource<S> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let rest = self.inner.len().saturating_sub(offset);
        let want = usize::try_from(rest).map_or(buf.len(), |rest| rest.min(buf.len()));
        if want == 0 {
            return Ok(0);
        }
        let cost = want as u64;
        let mut used = self.used.load(Ordering::Acquire);
        loop {
            let Some(total) = used.checked_add(cost).filter(|&total| total <= self.budget) else {
                return Err(io::Error::new(
                    io::ErrorKind::QuotaExceeded,
                    weavon_ast::join_text!(
                        "the reads of the source reached the limit of ",
                        self.budget,
                        " bytes"
                    ),
                ));
            };
            match self
                .used
                .compare_exchange_weak(used, total, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => break,
                Err(now) => used = now,
            }
        }
        let result = self.inner.read_at(offset, &mut buf[..want]);
        let read = result.as_ref().map_or(0, |&count| count as u64);
        self.used
            .fetch_sub(cost.saturating_sub(read), Ordering::AcqRel);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_slice_source_reads_partly_at_the_end_and_nothing_after_it() {
        let source = SliceSource(b"abcdef".as_slice());
        let mut buf = [0u8; 4];
        assert_eq!(source.len(), 6);
        assert_eq!(source.read_at(0, &mut buf).unwrap(), 4);
        assert_eq!(&buf, b"abcd");
        assert_eq!(source.read_at(4, &mut buf).unwrap(), 2);
        assert_eq!(&buf[..2], b"ef");
        assert_eq!(source.read_at(6, &mut buf).unwrap(), 0);
        assert_eq!(source.read_at(u64::MAX, &mut buf).unwrap(), 0);
        assert!(SliceSource(Vec::new()).is_empty());
        let shared: Arc<[u8]> = Arc::from(&b"xyz"[..]);
        assert_eq!(SliceSource(shared).read_at(1, &mut buf).unwrap(), 2);
    }

    #[test]
    fn read_exact_at_fills_the_buffer_or_reports_the_end() {
        let source = SliceSource(b"abcdef".to_vec());
        let mut buf = [0u8; 3];
        source.read_exact_at(3, &mut buf).unwrap();
        assert_eq!(&buf, b"def");
        let error = source.read_exact_at(4, &mut buf).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        let error = source.read_exact_at(u64::MAX, &mut buf).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        source.read_exact_at(u64::MAX, &mut []).unwrap();
    }

    struct OneByte(&'static [u8]);

    impl ByteSource for OneByte {
        fn len(&self) -> u64 {
            self.0.len() as u64
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            let rest = &self.0[usize::try_from(offset).unwrap().min(self.0.len())..];
            match (rest.first(), buf.first_mut()) {
                (Some(&byte), Some(slot)) => {
                    *slot = byte;
                    Ok(1)
                }
                _ => Ok(0),
            }
        }
    }

    #[test]
    fn read_exact_at_joins_partial_reads() {
        let mut buf = [0u8; 5];
        OneByte(b"hello").read_exact_at(0, &mut buf).unwrap();
        assert_eq!(&buf, b"hello");
    }

    #[test]
    fn a_bounded_source_refuses_the_read_that_passes_its_budget() {
        let source = BoundedByteSource::new(SliceSource(b"abcdefghij".as_slice()), 6);
        let mut buf = [0u8; 4];
        assert_eq!(source.read_at(0, &mut buf).unwrap(), 4);
        assert_eq!(source.remaining(), 2);
        let error = source.read_at(4, &mut buf).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::QuotaExceeded);
        assert_eq!(source.remaining(), 2);
        assert_eq!(source.read_at(4, &mut buf[..2]).unwrap(), 2);
        assert_eq!(&buf[..2], b"ef");
        assert_eq!(source.remaining(), 0);
        assert_eq!(source.read_at(10, &mut buf).unwrap(), 0);
        let error = source.read_exact_at(6, &mut buf[..1]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::QuotaExceeded);
    }

    #[test]
    fn a_bounded_source_charges_only_the_bytes_that_the_source_gave() {
        let source = BoundedByteSource::new(OneByte(b"hello"), 5);
        let mut buf = [0u8; 5];
        source.read_exact_at(0, &mut buf).unwrap();
        assert_eq!(&buf, b"hello");
        assert_eq!(source.remaining(), 0);
    }
}
