use weavon_core::byte_source::ByteSource;

use crate::cursor::{RangeReader, find_forward, read_range};
use crate::error::{CosError, Result};
use crate::filters::{Checked, Filter, decode, read_capped};
use crate::lexer::is_whitespace;
use crate::limits::CosLimits;
use crate::object::{Dict, Object};

const ENDSTREAM: &[u8] = b"endstream";
const KEYWORD_SEARCH_LEN: usize = 64;

pub(crate) fn extent(
    src: &dyn ByteSource,
    data_offset: u64,
    declared: Option<i64>,
    limits: &CosLimits,
) -> Result<u64> {
    if let Some(len) = declared.and_then(|len| u64::try_from(len).ok())
        && let Some(end) = data_offset.checked_add(len)
        && end <= src.len()
        && followed_by(src, end, ENDSTREAM)?
    {
        return Ok(len);
    }
    let ends_object = |at: u64| followed_by(src, at + ENDSTREAM.len() as u64, b"endobj");
    let Some(at) = find_forward(src, data_offset, ENDSTREAM, limits, ends_object)? else {
        return Err(CosError::malformed(
            data_offset,
            "a stream has no endstream keyword that endobj follows",
        ));
    };
    let from = at.saturating_sub(2).max(data_offset);
    let before = read_range(src, from, (at - from) as usize)?;
    let eol = if before.ends_with(b"\r\n") {
        2
    } else if before.ends_with(b"\n") || before.ends_with(b"\r") {
        1
    } else {
        0
    };
    Ok(at - data_offset - eol)
}

fn followed_by(src: &dyn ByteSource, at: u64, keyword: &[u8]) -> Result<bool> {
    let after = read_range(src, at, KEYWORD_SEARCH_LEN)?;
    let start = after
        .iter()
        .position(|&byte| !is_whitespace(byte))
        .unwrap_or(after.len());
    Ok(after[start..].starts_with(keyword))
}

pub(crate) struct Step {
    filter: Filter,
    parms: Option<Dict>,
}

pub(crate) fn filter_chain(
    dict: &Dict,
    data_offset: u64,
    resolve: &mut dyn FnMut(&Object) -> Result<Object>,
) -> Result<Vec<Step>> {
    let malformed = |reason| CosError::malformed(data_offset, reason);
    let names = match dict.get(b"Filter").map(&mut *resolve).transpose()? {
        None | Some(Object::Null) => return Ok(Vec::new()),
        Some(Object::Name(name)) => vec![name],
        Some(Object::Array(items)) => items
            .iter()
            .map(|item| match resolve(item)? {
                Object::Name(name) => Ok(name),
                _ => Err(malformed("a /Filter array has an item that is not a name")),
            })
            .collect::<Result<_>>()?,
        Some(_) => return Err(malformed("the /Filter value is not a name or an array")),
    };
    let parms = match dict.get(b"DecodeParms").map(&mut *resolve).transpose()? {
        None | Some(Object::Null) => Vec::new(),
        Some(Object::Dict(parms)) => vec![Some(parms)],
        Some(Object::Array(items)) => items
            .iter()
            .map(|item| match resolve(item)? {
                Object::Dict(parms) => Ok(Some(parms)),
                Object::Null => Ok(None),
                _ => Err(malformed(
                    "a /DecodeParms array has an item that is not a dictionary",
                )),
            })
            .collect::<Result<_>>()?,
        Some(_) => {
            return Err(malformed(
                "the /DecodeParms value is not a dictionary or an array",
            ));
        }
    };
    let mut parms = parms.into_iter();
    names
        .iter()
        .map(|name| {
            Ok(Step {
                filter: Filter::from_name(name)?,
                parms: parms.next().flatten(),
            })
        })
        .collect()
}

pub(crate) fn decode_data(
    src: &dyn ByteSource,
    data_offset: u64,
    data_len: u64,
    chain: &[Step],
    limits: &CosLimits,
) -> Result<Vec<u8>> {
    let mut raw = Checked::new(RangeReader::new(src, data_offset, data_len), limits);
    let Some((first, rest)) = chain.split_first() else {
        return read_capped(&mut raw, limits);
    };
    let mut data = decode(
        first.filter,
        &mut raw,
        first.parms.as_ref(),
        limits,
        data_offset,
    )?;
    for step in rest {
        data = decode(
            step.filter,
            &mut Checked::new(data.as_slice(), limits),
            step.parms.as_ref(),
            limits,
            data_offset,
        )?;
    }
    Ok(data)
}
