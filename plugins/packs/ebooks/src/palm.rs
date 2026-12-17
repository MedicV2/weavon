use std::ops::Range;

use weavon_plugin_sdk::{Failure, Input};

use crate::{MAX_RECORD_BYTES, read};

pub(crate) const TYPE_RANGE: Range<usize> = 60..68;
pub(crate) const KINDS: [[u8; 8]; 2] = [*b"BOOKMOBI", *b"TEXtREAd"];
const HEADER_LEN: u64 = 78;
const ENTRY_LEN: u64 = 8;
const NAME_LEN: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Mobi,
    PalmDoc,
}

pub(crate) struct PalmDb<'i> {
    input: &'i Input,
    pub(crate) kind: Kind,
    pub(crate) name: Vec<u8>,
    bounds: Vec<u64>,
}

pub(crate) fn be_u16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

pub(crate) fn be_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

impl<'i> PalmDb<'i> {
    pub(crate) fn open(input: &'i Input) -> Result<Self, Failure> {
        let head = read(input, 0, input.len().min(HEADER_LEN), HEADER_LEN)?;
        let kind = match head.get(TYPE_RANGE) {
            Some(b"BOOKMOBI") => Kind::Mobi,
            Some(b"TEXtREAd") => Kind::PalmDoc,
            _ => return Err(Failure::UnknownFormat),
        };
        let count = be_u16(&head, 76).ok_or(Failure::Malformed)?;
        let table_len = u64::from(count) * ENTRY_LEN;
        let table = read(input, HEADER_LEN, table_len, table_len)?;
        let mut bounds = Vec::with_capacity(usize::from(count) + 1);
        let mut previous = HEADER_LEN + table_len;
        let (entries, _) = table.as_chunks::<{ ENTRY_LEN as usize }>();
        for entry in entries {
            let offset = u64::from(be_u32(entry, 0).ok_or(Failure::Malformed)?);
            if offset < previous || offset > input.len() {
                return Err(Failure::Malformed);
            }
            bounds.push(offset);
            previous = offset;
        }
        bounds.push(input.len());
        let name = head.get(..NAME_LEN).unwrap_or_default();
        let name = name.split(|&byte| byte == 0).next().unwrap_or_default();
        Ok(PalmDb {
            input,
            kind,
            name: name.to_vec(),
            bounds,
        })
    }

    pub(crate) fn len(&self) -> usize {
        self.bounds.len() - 1
    }

    pub(crate) fn record(&self, index: usize) -> Result<Vec<u8>, Failure> {
        match (self.bounds.get(index), self.bounds.get(index + 1)) {
            (Some(&start), Some(&end)) => read(self.input, start, end - start, MAX_RECORD_BYTES),
            _ => Err(Failure::Malformed),
        }
    }
}
