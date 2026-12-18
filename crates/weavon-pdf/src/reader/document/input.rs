use std::borrow::Cow;
use std::ops::{Deref, Range};

use weavon_core::byte_source::ByteSource;

use super::parse_error;
use crate::PdfResult as Result;

pub(super) const FIRST_WINDOW: usize = 1 << 10;

pub(super) enum Input<'a> {
    Memory(&'a [u8]),
    Source {
        source: &'a dyn ByteSource,
        len: usize,
    },
}

pub(super) struct Window<'a> {
    pub(super) base: usize,
    pub(super) reaches_end: bool,
    data: Cow<'a, [u8]>,
}

impl Deref for Window<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.data
    }
}

impl<'a> Input<'a> {
    pub(super) fn len(&self) -> usize {
        match self {
            Input::Memory(bytes) => bytes.len(),
            Input::Source { len, .. } => *len,
        }
    }

    pub(super) fn window(&self, start: usize, min_len: usize) -> Result<Window<'a>> {
        Ok(match self {
            Input::Memory(bytes) => Window {
                base: 0,
                reaches_end: true,
                data: Cow::Borrowed(*bytes),
            },
            Input::Source { source, len: size } => {
                let start = start.min(*size);
                let end = start.saturating_add(min_len).min(*size);
                Window {
                    base: start,
                    reaches_end: end == *size,
                    data: Cow::Owned(read(*source, start..end)?),
                }
            }
        })
    }

    pub(super) fn bytes(&self, range: Range<usize>) -> Result<Option<Cow<'a, [u8]>>> {
        if range.start > range.end || range.end > self.len() {
            return Ok(None);
        }
        Ok(Some(match self {
            Input::Memory(bytes) => Cow::Borrowed(&bytes[range]),
            Input::Source { source, .. } => Cow::Owned(read(*source, range)?),
        }))
    }

    pub(super) fn find(&self, needle: &[u8], from: usize, to: usize) -> Result<Option<usize>> {
        let to = to.min(self.len());
        let mut start = from;
        let mut size = FIRST_WINDOW;
        while start < to {
            let window = self.window(start, size)?;
            let end = (window.base + window.len()).min(to);
            let found = window
                .get(..end - window.base)
                .and_then(|bytes| super::find(bytes, needle, start - window.base));
            if let Some(found) = found {
                return Ok(Some(window.base + found));
            }
            if end >= to {
                break;
            }
            start = (end + 1).saturating_sub(needle.len()).max(start + 1);
            size = size.saturating_mul(2).min(1 << 20);
        }
        Ok(None)
    }
}

fn read(source: &dyn ByteSource, range: Range<usize>) -> Result<Vec<u8>> {
    let mut data = vec![0; range.len()];
    source
        .read_exact_at(range.start as u64, &mut data)
        .map_err(|error| parse_error(weavon_ast::join_text!("the input does not read: ", error)))?;
    Ok(data)
}
