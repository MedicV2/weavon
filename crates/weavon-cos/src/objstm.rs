//! Object streams (ISO 32000-1, 7.5.7) and the cache of decoded ones.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use weavon_core::byte_source::SliceSource;

use crate::cursor::Cursor;
use crate::error::{CosError, Result};
use crate::lexer::{Token, next_token};
use crate::limits::{CosLimits, Limit};
use crate::object::{Dict, Object};
use crate::parser::parse_object;

const CACHE_BYTES: usize = 8 << 20;

pub(crate) struct ObjStm {
    data: Vec<u8>,
    offset: u64,
    pub(crate) objects: Vec<(u32, Range<usize>)>,
}

impl ObjStm {
    pub(crate) fn parse(
        data: Vec<u8>,
        dict: &Dict,
        offset: u64,
        limits: &CosLimits,
    ) -> Result<Self> {
        let malformed = |reason| CosError::malformed(offset, reason);
        if !dict.has_name(b"Type", b"ObjStm") {
            return Err(malformed(
                "a compressed object names a stream that is not an object stream",
            ));
        }
        let count = dict
            .get_int(b"N")
            .and_then(|count| u32::try_from(count).ok());
        let first = dict
            .get_int(b"First")
            .and_then(|first| usize::try_from(first).ok());
        let (Some(count), Some(first)) = (count, first) else {
            return Err(malformed("an object stream has no valid /N or /First"));
        };
        if count > limits.max_objects {
            return Err(CosError::Limit(Limit::Objects));
        }
        let src = SliceSource(data.as_slice());
        let mut cur = Cursor::new(&src, 0, limits);
        let mut header = Vec::new();
        for _ in 0..count {
            let pair = (next_token(&mut cur)?, next_token(&mut cur)?);
            let (Some(Token::Int(num)), Some(Token::Int(at))) = pair else {
                return Err(malformed(
                    "the header of an object stream is not pairs of integers",
                ));
            };
            let (Ok(num), Ok(at)) = (u32::try_from(num), usize::try_from(at)) else {
                return Err(malformed(
                    "the header of an object stream has a negative value",
                ));
            };
            header.push((num, first.saturating_add(at)));
        }
        if cur.pos() > first as u64 || first > data.len() {
            return Err(malformed(
                "the /First value of an object stream is not between its header and its end",
            ));
        }
        let ends = header.iter().skip(1).map(|&(_, start)| start);
        let objects = header
            .iter()
            .zip(ends.chain([data.len()]))
            .map(|(&(num, start), end)| {
                (start <= end && end <= data.len()).then_some((num, start..end))
            })
            .collect::<Option<_>>()
            .ok_or_else(|| malformed("the offsets of an object stream go down or past its end"))?;
        Ok(ObjStm {
            data,
            offset,
            objects,
        })
    }

    pub(crate) fn get(&self, num: u32, index: u32, limits: &CosLimits) -> Result<Object> {
        match self.objects.get(index as usize) {
            Some((found, bytes)) if *found == num => {
                parse_object(&self.data[bytes.clone()], limits)
            }
            _ => Err(CosError::malformed(
                self.offset,
                "the place of a compressed object in its object stream holds another object",
            )),
        }
    }
}

#[derive(Default)]
pub(crate) struct ObjStmCache {
    entries: VecDeque<(u32, Arc<ObjStm>)>,
}

impl ObjStmCache {
    pub(crate) fn get(&mut self, num: u32) -> Option<Arc<ObjStm>> {
        let place = self.entries.iter().position(|(found, _)| *found == num)?;
        let entry = self.entries.remove(place)?;
        let objstm = Arc::clone(&entry.1);
        self.entries.push_back(entry);
        Some(objstm)
    }

    pub(crate) fn put(&mut self, num: u32, objstm: Arc<ObjStm>) {
        self.entries.push_back((num, objstm));
        while self.entries.len() > 1
            && self
                .entries
                .iter()
                .map(|(_, objstm)| objstm.data.len())
                .sum::<usize>()
                > CACHE_BYTES
        {
            self.entries.pop_front();
        }
    }
}
