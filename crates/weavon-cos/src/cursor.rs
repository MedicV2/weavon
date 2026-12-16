use std::io;

use weavon_core::byte_source::ByteSource;

use crate::error::Result;
use crate::limits::CosLimits;

const WINDOW: usize = 4096;
const SEARCH_CHUNK: usize = 64 * 1024;

pub(crate) struct Cursor<'a> {
    src: &'a dyn ByteSource,
    limits: &'a CosLimits,
    len: u64,
    pos: u64,
    start: u64,
    window: Vec<u8>,
}

impl<'a> Cursor<'a> {
    pub(crate) fn new(src: &'a dyn ByteSource, pos: u64, limits: &'a CosLimits) -> Self {
        Cursor {
            src,
            limits,
            len: src.len(),
            pos,
            start: 0,
            window: Vec::new(),
        }
    }

    pub(crate) fn limits(&self) -> &'a CosLimits {
        self.limits
    }

    pub(crate) fn pos(&self) -> u64 {
        self.pos
    }

    pub(crate) fn seek(&mut self, pos: u64) {
        self.pos = pos;
    }

    pub(crate) fn peek(&mut self) -> Result<Option<u8>> {
        if let Some(byte) = self.buffered() {
            return Ok(Some(byte));
        }
        if self.pos >= self.len {
            return Ok(None);
        }
        self.limits.check()?;
        let want = usize::try_from(self.len - self.pos).map_or(WINDOW, |rest| rest.min(WINDOW));
        self.window.resize(want, 0);
        self.src.read_exact_at(self.pos, &mut self.window)?;
        self.start = self.pos;
        Ok(self.buffered())
    }

    pub(crate) fn next(&mut self) -> Result<Option<u8>> {
        let byte = self.peek()?;
        if byte.is_some() {
            self.pos += 1;
        }
        Ok(byte)
    }

    pub(crate) fn advance(&mut self) {
        self.pos = self.pos.saturating_add(1);
    }

    fn buffered(&self) -> Option<u8> {
        let index = usize::try_from(self.pos.checked_sub(self.start)?).ok()?;
        self.window.get(index).copied()
    }
}

pub(crate) fn read_range(src: &dyn ByteSource, offset: u64, len: usize) -> Result<Vec<u8>> {
    let rest = src.len().saturating_sub(offset);
    let want = usize::try_from(rest).map_or(len, |rest| rest.min(len));
    let mut buf = vec![0; want];
    src.read_exact_at(offset, &mut buf)?;
    Ok(buf)
}

pub(crate) fn find_forward(
    src: &dyn ByteSource,
    from: u64,
    needle: &[u8],
    limits: &CosLimits,
    mut accept: impl FnMut(u64) -> Result<bool>,
) -> Result<Option<u64>> {
    let mut base = from;
    loop {
        limits.check()?;
        let chunk = read_range(src, base, SEARCH_CHUNK)?;
        for (at, window) in chunk.windows(needle.len()).enumerate() {
            let at = base + at as u64;
            if window == needle && accept(at)? {
                return Ok(Some(at));
            }
        }
        if chunk.len() < SEARCH_CHUNK {
            return Ok(None);
        }
        base += (chunk.len() - needle.len() + 1) as u64;
    }
}

pub(crate) struct RangeReader<'a> {
    src: &'a dyn ByteSource,
    pos: u64,
    end: u64,
}

impl<'a> RangeReader<'a> {
    pub(crate) fn new(src: &'a dyn ByteSource, offset: u64, len: u64) -> Self {
        RangeReader {
            src,
            pos: offset,
            end: offset.saturating_add(len),
        }
    }
}

impl io::Read for RangeReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let rest = self.end.saturating_sub(self.pos);
        let want = usize::try_from(rest).map_or(buf.len(), |rest| rest.min(buf.len()));
        if want == 0 {
            return Ok(0);
        }
        let count = self.src.read_at(self.pos, &mut buf[..want])?;
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the source ends inside a stream",
            ));
        }
        self.pos += count as u64;
        Ok(count)
    }
}
