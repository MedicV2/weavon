use weavon_plugin_sdk::Failure;

use crate::palm::{PalmDb, be_u16, be_u32};
use crate::{MAX_INDEX_ENTRIES, MAX_TABLE_RECORDS};

const SKELETON_FRAGMENTS: u8 = 1;
const POSITION_AND_LENGTH: u8 = 6;

pub(crate) fn first_flow(fdst: &[u8], text_len: usize) -> Result<(usize, usize), Failure> {
    if !fdst.starts_with(b"FDST") {
        return Err(Failure::Malformed);
    }
    let data = be_u32(fdst, 4).ok_or(Failure::Malformed)? as usize;
    let count = be_u32(fdst, 8).ok_or(Failure::Malformed)?;
    let start = be_u32(fdst, data).ok_or(Failure::Malformed)? as usize;
    let end = be_u32(fdst, data + 4).ok_or(Failure::Malformed)? as usize;
    if count == 0 || start > end || end > text_len {
        return Err(Failure::Malformed);
    }
    Ok((start, end))
}

#[derive(Debug, Clone, Copy)]
struct TagSpec {
    tag: u8,
    values: u8,
    mask: u8,
    end: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Entry {
    label: Vec<u8>,
    tags: Vec<(u8, Vec<u64>)>,
}

impl Entry {
    fn values(&self, tag: u8) -> Option<&[u64]> {
        self.tags
            .iter()
            .find(|(found, _)| *found == tag)
            .map(|(_, values)| values.as_slice())
    }
}

fn number(bytes: &[u8], at: &mut usize) -> Result<u64, Failure> {
    let mut value: u64 = 0;
    for _ in 0..9 {
        let byte = *bytes.get(*at).ok_or(Failure::Malformed)?;
        *at += 1;
        value = (value << 7) | u64::from(byte & 0x7F);
        if byte & 0x80 != 0 {
            return Ok(value);
        }
    }
    Err(Failure::Malformed)
}

fn size(value: u64) -> Result<usize, Failure> {
    usize::try_from(value).map_err(|_| Failure::Malformed)
}

fn tag_table(header: &[u8]) -> Result<(usize, Vec<TagSpec>), Failure> {
    let start = be_u32(header, 4).ok_or(Failure::Malformed)? as usize;
    let tagx = header.get(start..).ok_or(Failure::Malformed)?;
    if !tagx.starts_with(b"TAGX") {
        return Err(Failure::Malformed);
    }
    let len = be_u32(tagx, 4).ok_or(Failure::Malformed)? as usize;
    let control = be_u32(tagx, 8).ok_or(Failure::Malformed)? as usize;
    let table = tagx.get(12..len).ok_or(Failure::Malformed)?;
    let (specs, _) = table.as_chunks::<4>();
    let specs = specs
        .iter()
        .map(|&[tag, values, mask, flags]| TagSpec {
            tag,
            values,
            mask,
            end: flags & 1 != 0,
        })
        .collect();
    Ok((control, specs))
}

fn entry(bytes: &[u8], control: usize, specs: &[TagSpec]) -> Result<Entry, Failure> {
    let label_len = usize::from(*bytes.first().ok_or(Failure::Malformed)?);
    let label = bytes.get(1..1 + label_len).ok_or(Failure::Malformed)?;
    let controls = bytes
        .get(1 + label_len..1 + label_len + control)
        .ok_or(Failure::Malformed)?;
    let mut at = 1 + label_len + control;
    let mut counts = Vec::new();
    let mut control_index = 0;
    for spec in specs {
        if spec.end {
            control_index += 1;
            continue;
        }
        let byte = *controls.get(control_index).ok_or(Failure::Malformed)?;
        let value = byte & spec.mask;
        if value == 0 || spec.mask == 0 {
            continue;
        }
        let count = if value != spec.mask {
            Count::Groups(u64::from(value >> spec.mask.trailing_zeros()))
        } else if spec.mask.count_ones() > 1 {
            Count::Bytes(number(bytes, &mut at)?)
        } else {
            Count::Groups(1)
        };
        counts.push((spec, count));
    }
    let mut tags = Vec::with_capacity(counts.len());
    for (spec, count) in counts {
        let mut values = Vec::new();
        match count {
            Count::Groups(groups) => {
                for _ in 0..groups * u64::from(spec.values) {
                    values.push(number(bytes, &mut at)?);
                }
            }
            Count::Bytes(len) => {
                let end = at.checked_add(size(len)?).ok_or(Failure::Malformed)?;
                while at < end {
                    values.push(number(bytes, &mut at)?);
                }
            }
        }
        tags.push((spec.tag, values));
    }
    Ok(Entry {
        label: label.to_vec(),
        tags,
    })
}

enum Count {
    Groups(u64),
    Bytes(u64),
}

pub(crate) fn read_index(db: &PalmDb<'_>, first: usize) -> Result<Vec<Entry>, Failure> {
    let header = db.record(first)?;
    if !header.starts_with(b"INDX") {
        return Err(Failure::Malformed);
    }
    let (control, specs) = tag_table(&header)?;
    let records = be_u32(&header, 24).ok_or(Failure::Malformed)?;
    if records > MAX_TABLE_RECORDS {
        return Err(Failure::Limit);
    }
    let mut entries = Vec::new();
    for number in 1..=records as usize {
        let record = db.record(first + number)?;
        if !record.starts_with(b"INDX") {
            return Err(Failure::Malformed);
        }
        let idxt = be_u32(&record, 20).ok_or(Failure::Malformed)? as usize;
        let count = be_u32(&record, 24).ok_or(Failure::Malformed)? as usize;
        if record.get(idxt..idxt + 4) != Some(b"IDXT") {
            return Err(Failure::Malformed);
        }
        if count > MAX_INDEX_ENTRIES - entries.len() {
            return Err(Failure::Limit);
        }
        for index in 0..count {
            let start =
                usize::from(be_u16(&record, idxt + 4 + 2 * index).ok_or(Failure::Malformed)?);
            let end = if index + 1 < count {
                usize::from(be_u16(&record, idxt + 6 + 2 * index).ok_or(Failure::Malformed)?)
            } else {
                idxt
            };
            let bytes = record.get(start..end).ok_or(Failure::Malformed)?;
            entries.push(entry(bytes, control, &specs)?);
        }
    }
    Ok(entries)
}

fn position_and_length(entry: &Entry) -> Result<(usize, usize), Failure> {
    match entry.values(POSITION_AND_LENGTH) {
        Some([position, len, ..]) => Ok((size(*position)?, size(*len)?)),
        _ => Err(Failure::Malformed),
    }
}

pub(crate) fn files(
    text: &[u8],
    skeletons: &[Entry],
    fragments: &[Entry],
    each: &mut dyn FnMut(&[u8]) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let mut fragments = fragments.iter();
    for skeleton in skeletons {
        let count = match skeleton.values(SKELETON_FRAGMENTS) {
            Some([count, ..]) => *count,
            _ => return Err(Failure::Malformed),
        };
        let (start, len) = position_and_length(skeleton)?;
        let mut file = slice(text, start, len)?.to_vec();
        let mut next = start + len;
        for _ in 0..count {
            let fragment = fragments.next().ok_or(Failure::Malformed)?;
            let insert = std::str::from_utf8(&fragment.label)
                .ok()
                .and_then(|label| label.parse::<usize>().ok())
                .ok_or(Failure::Malformed)?;
            let (_, len) = position_and_length(fragment)?;
            let piece = slice(text, next, len)?;
            let at = insert
                .checked_sub(start)
                .filter(|at| *at <= file.len())
                .ok_or(Failure::Malformed)?;
            file.splice(at..at, piece.iter().copied());
            next += len;
        }
        each(&file)?;
    }
    match fragments.next() {
        Some(_) => Err(Failure::Malformed),
        None => Ok(()),
    }
}

fn slice(text: &[u8], start: usize, len: usize) -> Result<&[u8], Failure> {
    start
        .checked_add(len)
        .and_then(|end| text.get(start..end))
        .ok_or(Failure::Malformed)
}
