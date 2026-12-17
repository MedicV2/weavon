use weavon_ast::{Block, Meta, MetaValue};
use weavon_plugin_sdk::{Failure, Input, Output};

use crate::charset::{Encoding, cp1252};
use crate::html::{attr, find_byte};
use crate::huff::Huffman;
use crate::markup::{self, Anchors, Emit};
use crate::palm::{Kind, PalmDb, be_u16, be_u32};
use crate::render::{DocumentWriter, insert_values, meta_text};
use crate::{MAX_TABLE_RECORDS, MAX_TEXT_BYTES, indx, lz77};

const NO_RECORD: u32 = u32::MAX;
const MOBI_START: usize = 16;
const EXTH_FLAGS: usize = 128;
const MIN_HEADER_LEN: usize = EXTH_FLAGS + 4 - MOBI_START;
const HAS_EXTH: u32 = 0x40;
const KF8_VERSION: u32 = 8;
const MAX_DECODED_RECORD: usize = 1 << u16::BITS;

const EXTH_AUTHOR: u32 = 100;
const EXTH_PUBLISHER: u32 = 101;
const EXTH_DESCRIPTION: u32 = 103;
const EXTH_ISBN: u32 = 104;
const EXTH_SUBJECT: u32 = 105;
const EXTH_DATE: u32 = 106;
const EXTH_KF8_BOUNDARY: u32 = 121;
const EXTH_TITLE: u32 = 503;
const EXTH_LANGUAGE: u32 = 524;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compression {
    None,
    PalmDoc,
    Huffman { first: u32, count: u32 },
}

enum Decoder {
    None,
    PalmDoc,
    Huffman(Box<Huffman>),
}

struct Mobi {
    encoding: Encoding,
    version: u32,
    first_non_book: Option<u32>,
    full_name: Vec<u8>,
    huff: Compression,
    extra_flags: u16,
    fdst: Option<u32>,
    fragments: Option<u32>,
    skeletons: Option<u32>,
    exth: Vec<(u32, Vec<u8>)>,
}

struct Part {
    base: usize,
    compression: Compression,
    text_length: u32,
    record_count: u16,
    mobi: Option<Mobi>,
}

impl Mobi {
    fn exth(&self, kind: u32) -> impl Iterator<Item = &[u8]> {
        self.exth
            .iter()
            .filter(move |(found, _)| *found == kind)
            .map(|(_, data)| data.as_slice())
    }

    fn exth_number(&self, kind: u32) -> Result<Option<u32>, Failure> {
        match self.exth(kind).next() {
            Some(data) => be_u32(data, 0).map(Some).ok_or(Failure::Malformed),
            None => Ok(None),
        }
    }

    fn is_kf8(&self) -> bool {
        self.version >= KF8_VERSION
    }
}

fn number(record: &[u8], at: usize) -> Result<u32, Failure> {
    be_u32(record, at).ok_or(Failure::Malformed)
}

fn record_number(value: u32) -> Option<u32> {
    (value != NO_RECORD).then_some(value)
}

fn parse_exth(record: &[u8], at: usize) -> Result<Vec<(u32, Vec<u8>)>, Failure> {
    if record.get(at..at + 4) != Some(b"EXTH") {
        return Err(Failure::Malformed);
    }
    let end = at
        .checked_add(number(record, at + 4)? as usize)
        .filter(|end| *end <= record.len())
        .ok_or(Failure::Malformed)?;
    let count = number(record, at + 8)?;
    let mut records = Vec::new();
    let mut next = at + 12;
    for _ in 0..count {
        let kind = number(record, next)?;
        let len = number(record, next + 4)? as usize;
        let data = len
            .checked_sub(8)
            .and_then(|data_len| record.get(next + 8..next + 8 + data_len))
            .filter(|_| next + len <= end)
            .ok_or(Failure::Malformed)?;
        records.push((kind, data.to_vec()));
        next += len;
    }
    Ok(records)
}

fn parse_mobi(record: &[u8]) -> Result<Mobi, Failure> {
    if record.get(MOBI_START..MOBI_START + 4) != Some(b"MOBI") {
        return Err(Failure::Malformed);
    }
    let header_len = number(record, 20)? as usize;
    if header_len < MIN_HEADER_LEN || header_len > record.len() - MOBI_START {
        return Err(Failure::Malformed);
    }
    let header_end = MOBI_START + header_len;
    let field = |at: usize| {
        if at + 4 <= header_end {
            number(record, at).map(Some)
        } else {
            Ok(None)
        }
    };
    let encoding = match number(record, 28)? {
        65001 => Encoding::Utf8,
        1252 => Encoding::Cp1252,
        _ => return Err(Failure::Malformed),
    };
    let version = number(record, 36)?;
    let name_start = number(record, 84)? as usize;
    let full_name = name_start
        .checked_add(number(record, 88)? as usize)
        .and_then(|name_end| record.get(name_start..name_end))
        .ok_or(Failure::Malformed)?;
    let extra_flags = field(240)?.map_or(0, |flags| flags as u16);
    let kf8_record = |at: usize| {
        if version >= KF8_VERSION {
            Ok(field(at)?.and_then(record_number))
        } else {
            Ok(None)
        }
    };
    let exth = match number(record, EXTH_FLAGS)? & HAS_EXTH {
        0 => Vec::new(),
        _ => parse_exth(record, header_end)?,
    };
    Ok(Mobi {
        encoding,
        version,
        first_non_book: record_number(number(record, 80)?),
        full_name: full_name.to_vec(),
        huff: Compression::Huffman {
            first: number(record, 112)?,
            count: number(record, 116)?,
        },
        extra_flags,
        fdst: kf8_record(192)?,
        fragments: kf8_record(248)?,
        skeletons: kf8_record(252)?,
        exth,
    })
}

fn parse_part(db: &PalmDb<'_>, base: usize) -> Result<Part, Failure> {
    let record = db.record(base)?;
    let field = |at: usize| be_u16(&record, at).ok_or(Failure::Malformed);
    let mobi = match db.kind {
        Kind::Mobi => {
            let mobi = parse_mobi(&record)?;
            if field(12)? != 0 {
                return Err(Failure::Encrypted);
            }
            Some(mobi)
        }
        Kind::PalmDoc => None,
    };
    let compression = match (field(0)?, &mobi) {
        (1, _) => Compression::None,
        (2, _) => Compression::PalmDoc,
        (17480, Some(mobi)) => mobi.huff,
        _ => return Err(Failure::Malformed),
    };
    Ok(Part {
        base,
        compression,
        text_length: number(&record, 4)?,
        record_count: field(8)?,
        mobi,
    })
}

fn book_part(db: &PalmDb<'_>) -> Result<Part, Failure> {
    let first = parse_part(db, 0)?;
    let boundary = match &first.mobi {
        Some(mobi) => mobi.exth_number(EXTH_KF8_BOUNDARY)?,
        None => None,
    };
    let Some(boundary) = boundary.and_then(record_number) else {
        return Ok(first);
    };
    let part = parse_part(db, boundary as usize)?;
    match &part.mobi {
        Some(mobi) if mobi.is_kf8() && part.base > 0 => Ok(part),
        _ => Err(Failure::Malformed),
    }
}

/// The size of the trailing entry at the end of `data`. Its last up to 4
/// bytes are a number, with the high bit on its first byte, that counts
/// the whole entry.
fn entry_size(data: &[u8]) -> usize {
    data[data.len().saturating_sub(4)..]
        .iter()
        .fold(0, |size, &byte| match byte & 0x80 {
            0 => (size << 7) | usize::from(byte),
            _ => usize::from(byte & 0x7F),
        })
}

/// Removes the trailing entries of a text record. Bits 1 to 15 of `flags`
/// each add one entry, and bit 0 adds the bytes of a multibyte character
/// that continues in the next record, just before the other entries.
fn strip_trailing(record: &[u8], flags: u16) -> Result<&[u8], Failure> {
    let mut end = record.len();
    for bit in 1..16 {
        if flags & (1 << bit) != 0 {
            end = end
                .checked_sub(entry_size(&record[..end]))
                .ok_or(Failure::Malformed)?;
        }
    }
    if flags & 1 != 0 {
        let last = *record[..end].last().ok_or(Failure::Malformed)?;
        end = end
            .checked_sub(usize::from(last & 3) + 1)
            .ok_or(Failure::Malformed)?;
    }
    Ok(&record[..end])
}

fn record_at(part: &Part, number: u32) -> Result<usize, Failure> {
    part.base
        .checked_add(number as usize)
        .ok_or(Failure::Malformed)
}

fn huffman(db: &PalmDb<'_>, part: &Part, first: u32, count: u32) -> Result<Huffman, Failure> {
    if count > MAX_TABLE_RECORDS {
        return Err(Failure::Limit);
    }
    if count < 2 {
        return Err(Failure::Malformed);
    }
    let first = record_at(part, first)?;
    let mut huffman = Huffman::new(&db.record(first)?)?;
    for index in first + 1..first + count as usize {
        huffman.read_cdic(&db.record(index)?)?;
    }
    Ok(huffman)
}

fn text(db: &PalmDb<'_>, part: &Part) -> Result<Vec<u8>, Failure> {
    let text_length = part.text_length as usize;
    if u64::from(part.text_length) > MAX_TEXT_BYTES {
        return Err(Failure::Limit);
    }
    let count = u32::from(part.record_count);
    let last = record_at(part, count)?;
    let past_text = part
        .mobi
        .as_ref()
        .and_then(|mobi| mobi.first_non_book)
        .is_some_and(|first_non_book| first_non_book <= count);
    if last >= db.len() || past_text {
        return Err(Failure::Malformed);
    }
    let flags = part.mobi.as_ref().map_or(0, |mobi| mobi.extra_flags);
    let mut decoder = match part.compression {
        Compression::None => Decoder::None,
        Compression::PalmDoc => Decoder::PalmDoc,
        Compression::Huffman { first, count } => {
            Decoder::Huffman(Box::new(huffman(db, part, first, count)?))
        }
    };
    let mut text = Vec::new();
    text.try_reserve_exact(text_length)
        .map_err(|_| Failure::Limit)?;
    for index in part.base + 1..=last {
        let record = db.record(index)?;
        let body = strip_trailing(&record, flags)?;
        let decoded = match &mut decoder {
            Decoder::None => body.to_vec(),
            Decoder::PalmDoc => lz77::decompress(body, MAX_DECODED_RECORD)?,
            Decoder::Huffman(huffman) => huffman.unpack(body, MAX_DECODED_RECORD)?,
        };
        if (text.len() + decoded.len()) as u64 > MAX_TEXT_BYTES {
            return Err(Failure::Limit);
        }
        text.extend_from_slice(&decoded);
    }
    if text.len() < text_length {
        return Err(Failure::Malformed);
    }
    text.truncate(text_length);
    Ok(text)
}

fn filepos_targets(html: &[u8]) -> Vec<u32> {
    const KEY: &[u8] = b"filepos";
    let mut targets = Vec::new();
    let mut at = 0;
    while let Some(found) = html.get(at..).and_then(|rest| find_byte(rest, b'=')) {
        let name_end = html[..at + found].trim_ascii_end().len();
        at += found + 1;
        let Some(start) = name_end.checked_sub(KEY.len()) else {
            continue;
        };
        if !html[start..name_end].eq_ignore_ascii_case(KEY) {
            continue;
        }
        let value = attr(&html[start..], "filepos").unwrap_or_default();
        let digits = value
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        let offset = std::str::from_utf8(&value[..digits])
            .ok()
            .and_then(|digits| digits.parse::<u32>().ok());
        targets.extend(offset);
    }
    targets
}

fn meta(db: &PalmDb<'_>, part: &Part) -> Result<Meta, Failure> {
    let mut meta = Meta::default();
    let Some(mobi) = &part.mobi else {
        if let Some(title) = meta_text(&cp1252(&db.name)) {
            meta.insert("title", title);
        }
        return Ok(meta);
    };
    let decode = |data: &[u8]| mobi.encoding.decode(data).into_owned();
    let title = mobi
        .exth(EXTH_TITLE)
        .next()
        .or(Some(mobi.full_name.as_slice()).filter(|name| !name.is_empty()))
        .map_or_else(|| cp1252(&db.name), decode);
    if let Some(title) = meta_text(&title) {
        meta.insert("title", title);
    }
    let texts = |kind: u32| {
        mobi.exth(kind)
            .filter_map(|data| meta_text(&decode(data)))
            .collect::<Vec<_>>()
    };
    insert_values(&mut meta, "author", texts(EXTH_AUTHOR));
    insert_values(&mut meta, "subject", texts(EXTH_SUBJECT));
    for (kind, key) in [(EXTH_PUBLISHER, "publisher"), (EXTH_ISBN, "identifier")] {
        if let Some(value) = texts(kind).into_iter().next() {
            meta.insert(key, value);
        }
    }
    for (kind, key) in [(EXTH_DATE, "date"), (EXTH_LANGUAGE, "lang")] {
        if let Some(data) = mobi.exth(kind).next() {
            let value = decode(data).trim().to_owned();
            if !value.is_empty() {
                meta.insert(key, MetaValue::MetaString(value.into()));
            }
        }
    }
    if let Some(data) = mobi.exth(EXTH_DESCRIPTION).next() {
        let mut blocks: Vec<Block> = Vec::new();
        markup::blocks(data, mobi.encoding, &Anchors::default(), &mut |block| {
            blocks.push(block);
            Ok(())
        })?;
        if !blocks.is_empty() {
            meta.insert("description", MetaValue::MetaBlocks(blocks));
        }
    }
    Ok(meta)
}

fn kf8_blocks(
    db: &PalmDb<'_>,
    part: &Part,
    mobi: &Mobi,
    text: &[u8],
    emit: &mut Emit<'_>,
) -> Result<(), Failure> {
    let (start, end) = match mobi.fdst {
        None => (0, text.len()),
        Some(fdst) => indx::first_flow(&db.record(record_at(part, fdst)?)?, text.len())?,
    };
    let flow = &text[start..end];
    let no_anchors = Anchors::default();
    let (Some(skeletons), Some(fragments)) = (mobi.skeletons, mobi.fragments) else {
        return markup::blocks(flow, mobi.encoding, &no_anchors, emit);
    };
    let skeletons = indx::read_index(db, record_at(part, skeletons)?)?;
    let fragments = indx::read_index(db, record_at(part, fragments)?)?;
    indx::files(flow, &skeletons, &fragments, &mut |file| {
        markup::blocks(file, mobi.encoding, &no_anchors, emit)
    })
}

pub(crate) fn write(input: &Input, output: &mut Output) -> Result<(), Failure> {
    let db = PalmDb::open(input)?;
    let part = book_part(&db)?;
    let text = text(&db, &part)?;
    let meta = meta(&db, &part)?;
    let mut doc = DocumentWriter::start(output, &meta)?;
    let emit: &mut Emit<'_> = &mut |block| doc.block(&block);
    match &part.mobi {
        None => markup::plain_blocks(&cp1252(&text), emit)?,
        Some(mobi) if mobi.is_kf8() => kf8_blocks(&db, &part, mobi, &text, emit)?,
        Some(mobi) => {
            let anchors = Anchors::new(filepos_targets(&text));
            markup::blocks(&text, mobi.encoding, &anchors, emit)?;
        }
    }
    doc.finish()
}
