//! Reads of the input through the [`ByteSource`] of the plugin input,
//! bounded reads, and a little-endian cursor over one range of the input.

use std::io;

use weavon_core::byte_source::ByteSource;
use weavon_plugin_sdk::Input;

use crate::MailError;

pub(crate) struct PluginSource<'a>(pub(crate) &'a Input);

impl ByteSource for PluginSource<'_> {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        Ok(self.0.read_at(offset, buf)?)
    }
}

pub(crate) fn read_vec(
    source: &dyn ByteSource,
    offset: u64,
    len: u64,
    cap: u64,
) -> Result<Vec<u8>, MailError> {
    if len > cap {
        return Err(MailError::Limit);
    }
    if offset.checked_add(len).is_none_or(|end| end > source.len()) {
        return Err(MailError::Malformed);
    }
    let mut bytes = vec![0; usize::try_from(len).map_err(|_| MailError::Limit)?];
    read_exact(source, offset, &mut bytes)?;
    Ok(bytes)
}

pub(crate) fn read_exact(
    source: &dyn ByteSource,
    offset: u64,
    buf: &mut [u8],
) -> Result<(), MailError> {
    source.read_exact_at(offset, buf).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            MailError::Malformed
        } else {
            MailError::Input
        }
    })
}

pub(crate) struct Cursor<'a> {
    source: &'a dyn ByteSource,
    pos: u64,
    end: u64,
}

impl<'a> Cursor<'a> {
    pub(crate) fn new(source: &'a dyn ByteSource, pos: u64, end: u64) -> Self {
        Cursor { source, pos, end }
    }

    pub(crate) fn position(&self) -> u64 {
        self.pos
    }

    pub(crate) fn remaining(&self) -> u64 {
        self.end.saturating_sub(self.pos)
    }

    fn take(&mut self, len: u64) -> Result<u64, MailError> {
        if len > self.remaining() {
            return Err(MailError::Malformed);
        }
        let start = self.pos;
        self.pos += len;
        Ok(start)
    }

    pub(crate) fn skip(&mut self, len: u64) -> Result<(), MailError> {
        self.take(len).map(drop)
    }

    pub(crate) fn skip_padding(&mut self, len: u64) -> Result<(), MailError> {
        self.skip((4 - len % 4) % 4)
    }

    pub(crate) fn fill(&mut self, buf: &mut [u8]) -> Result<(), MailError> {
        let start = self.take(buf.len() as u64)?;
        read_exact(self.source, start, buf)
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N], MailError> {
        let mut bytes = [0; N];
        self.fill(&mut bytes)?;
        Ok(bytes)
    }

    pub(crate) fn u8(&mut self) -> Result<u8, MailError> {
        Ok(self.array::<1>()?[0])
    }

    pub(crate) fn u16(&mut self) -> Result<u16, MailError> {
        self.array().map(u16::from_le_bytes)
    }

    pub(crate) fn u32(&mut self) -> Result<u32, MailError> {
        self.array().map(u32::from_le_bytes)
    }

    pub(crate) fn u64(&mut self) -> Result<u64, MailError> {
        self.array().map(u64::from_le_bytes)
    }

    pub(crate) fn bytes(&mut self, len: u64, cap: u64) -> Result<Vec<u8>, MailError> {
        if len > cap {
            return Err(MailError::Limit);
        }
        let start = self.take(len)?;
        read_vec(self.source, start, len, cap)
    }
}
