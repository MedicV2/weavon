use super::{BlockRow, DocRow, EntityRow, Str, Tables, TermRow};
use crate::codec::bytes::ByteReader;
use crate::codec::{Section, unframe};
use crate::document::{BlockKind, DocPath, FileStamp, is_locator};
use crate::entity::EntityKind;
use crate::error::IndexError;
use crate::limits::{IndexConfig, IndexLimits, Interrupt, check_limit};
use crate::segment::SegmenterId;

const TERMS_PER_CHECK: usize = 4096;
const MIN_DOC: usize = 1 + 1 + 32 + 8 + 4 + 8 + 1 + 1 + 4 + 4;
const MIN_BLOCK: usize = 1 + 2 + 1 + 1;
const MIN_TERM: usize = 2 + 1 + 1;
const MIN_ENTITY: usize = 1 + 2 + 2 + 4;

pub(super) fn decode(
    file: &[u8],
    config: &IndexConfig,
    interrupt: &Interrupt,
) -> Result<Tables, IndexError> {
    interrupt.check()?;
    let limits = &config.limits;
    let parts = unframe(file, limits)?;
    let reader = |section: Section| ByteReader::new(parts[section as usize], section.name());
    let mut meta = reader(Section::Meta);
    let label = meta.str()?;
    let segmenter = SegmenterId::new(label, meta.array::<32>()?);
    let max_token_bytes = meta.u32()?;
    let total_tokens = meta.u64()?;
    let posting_count = meta.u64()?;
    meta.finish()?;
    let given = config.segmenter.id();
    if segmenter != given {
        return Err(IndexError::SegmenterMismatch {
            index: segmenter.label().to_owned(),
            given: given.label().to_owned(),
        });
    }
    if max_token_bytes != limits.max_token_bytes {
        return Err(IndexError::TokenLimitMismatch {
            index: max_token_bytes,
            given: limits.max_token_bytes,
        });
    }
    check_limit("max_postings", posting_count, limits.max_postings)?;
    let mut tables = Tables {
        segmenter,
        docs: Vec::new(),
        blocks: Vec::new(),
        strings: String::new(),
        text: String::new(),
        terms: Vec::new(),
        term_text: String::new(),
        postings: parts[Section::Postings as usize].to_vec(),
        entities: Vec::new(),
        total_tokens,
    };
    decode_docs(&mut tables, reader(Section::Docs), limits)?;
    decode_blocks(
        &mut tables,
        reader(Section::Blocks),
        parts[Section::Text as usize],
        limits,
    )?;
    decode_terms(&mut tables, reader(Section::Terms), limits, interrupt)?;
    check_postings(&tables, posting_count, interrupt)?;
    decode_entities(&mut tables, reader(Section::Entities), limits)?;
    Ok(tables)
}

fn push_str(pool: &mut String, text: &str) -> Str {
    let start = pool.len() as u32;
    pool.push_str(text);
    Str {
        start,
        len: text.len() as u32,
    }
}

fn decode_docs(
    tables: &mut Tables,
    mut docs: ByteReader<'_>,
    limits: &IndexLimits,
) -> Result<(), IndexError> {
    let count = docs.count(MIN_DOC)?;
    check_limit(
        "max_documents",
        count as u64,
        u64::from(limits.max_documents),
    )?;
    tables.docs.reserve_exact(count);
    let mut block_start = 0u32;
    let mut tokens = 0u64;
    for _ in 0..count {
        let path = DocPath::new(docs.str()?)
            .ok()
            .filter(|path| tables.docs.last().is_none_or(|last| last.path < *path))
            .ok_or_else(|| docs.corrupt("a path is not valid or not in order"))?;
        let content_hash = docs.array::<32>()?;
        let stamp = FileStamp {
            mtime_secs: docs.i64()?,
            mtime_nanos: docs.u32()?,
            size: docs.u64()?,
        };
        let format = docs.str()?;
        let title = docs.str()?;
        let doc_tokens = docs.u32()?;
        let block_count = docs.u32()?;
        if stamp.mtime_nanos >= 1_000_000_000 {
            return Err(docs.corrupt("a time is out of range"));
        }
        check_limit("max_text_bytes", title.len() as u64, limits.max_text_bytes)?;
        check_limit(
            "max_blocks",
            u64::from(block_count),
            u64::from(limits.max_blocks),
        )?;
        let block_end = block_start
            .checked_add(block_count)
            .ok_or_else(|| docs.corrupt("the block count is too large"))?;
        tokens += u64::from(doc_tokens);
        tables.docs.push(DocRow {
            path,
            content_hash,
            stamp,
            format: push_str(&mut tables.strings, format),
            title: push_str(&mut tables.strings, title),
            tokens: doc_tokens,
            blocks: block_start..block_end,
        });
        block_start = block_end;
    }
    docs.finish()?;
    if tokens != tables.total_tokens {
        return Err(docs.corrupt("the token counts do not add up to the total"));
    }
    Ok(())
}

fn decode_blocks(
    tables: &mut Tables,
    mut blocks: ByteReader<'_>,
    text: &[u8],
    limits: &IndexLimits,
) -> Result<(), IndexError> {
    let count = blocks.count(MIN_BLOCK)?;
    let expected = tables.docs.last().map_or(0, |doc| doc.blocks.end);
    if count as u64 != u64::from(expected) {
        return Err(blocks.corrupt("the block count does not match the documents"));
    }
    let text = std::str::from_utf8(text).map_err(|_| IndexError::Corrupt {
        section: Section::Text.name(),
        reason: "the text is not UTF-8",
    })?;
    tables.blocks.reserve_exact(count);
    let mut offset = 0usize;
    for doc in &tables.docs {
        let mut text_bytes = u64::from(doc.title.len);
        for _ in doc.blocks.clone() {
            let kind = BlockKind::from_code(blocks.u8()?)
                .ok_or_else(|| blocks.corrupt("a block kind is unknown"))?;
            let locator = blocks.str()?;
            if !is_locator(locator) {
                return Err(blocks.corrupt("a locator is not valid"));
            }
            let source_span = match blocks.u8()? {
                0 => None,
                1 => {
                    let (start, end) = (blocks.u64()?, blocks.u64()?);
                    if start > end {
                        return Err(blocks.corrupt("a source span ends before it starts"));
                    }
                    Some(start..end)
                }
                _ => return Err(blocks.corrupt("a source span flag is not 0 or 1")),
            };
            let len = usize::try_from(blocks.varint()?).unwrap_or(usize::MAX);
            let end = offset.checked_add(len).filter(|&end| end <= text.len());
            let Some(end) = end.filter(|&end| text.is_char_boundary(end)) else {
                return Err(blocks.corrupt("a block text is out of range"));
            };
            text_bytes += len as u64;
            check_limit("max_text_bytes", text_bytes, limits.max_text_bytes)?;
            tables.blocks.push(BlockRow {
                kind,
                locator: push_str(&mut tables.strings, locator),
                text: Str {
                    start: offset as u32,
                    len: len as u32,
                },
                source_span,
            });
            offset = end;
        }
    }
    blocks.finish()?;
    if offset != text.len() {
        return Err(blocks.corrupt("the text section has bytes that no block uses"));
    }
    tables.text = text.to_owned();
    Ok(())
}

fn decode_terms(
    tables: &mut Tables,
    mut terms: ByteReader<'_>,
    limits: &IndexLimits,
    interrupt: &Interrupt,
) -> Result<(), IndexError> {
    let count = terms.count(MIN_TERM)?;
    check_limit("max_terms", count as u64, u64::from(limits.max_terms))?;
    tables.terms.reserve_exact(count);
    let doc_count = tables.docs.len() as u64;
    let mut previous: Option<&str> = None;
    let mut offset = 0usize;
    let mut postings = 0u64;
    for index in 0..count {
        if index % TERMS_PER_CHECK == 0 {
            interrupt.check()?;
        }
        let term = terms.str()?;
        if term.is_empty() || previous.is_some_and(|previous| previous >= term) {
            return Err(terms.corrupt("a term is empty or not in order"));
        }
        previous = Some(term);
        let df = terms.varint()?;
        let len = usize::try_from(terms.varint()?).unwrap_or(usize::MAX);
        let end = offset
            .checked_add(len)
            .filter(|&end| end <= tables.postings.len());
        let Some(end) = end.filter(|_| df >= 1 && df <= doc_count) else {
            return Err(terms.corrupt("a document count or a postings length is out of range"));
        };
        postings += df;
        check_limit("max_postings", postings, limits.max_postings)?;
        tables.terms.push(TermRow {
            text: push_str(&mut tables.term_text, term),
            df: df as u32,
            postings: offset as u32..end as u32,
        });
        offset = end;
    }
    terms.finish()?;
    if offset != tables.postings.len() {
        return Err(IndexError::Corrupt {
            section: Section::Postings.name(),
            reason: "the section has bytes that no term uses",
        });
    }
    Ok(())
}

fn check_postings(
    tables: &Tables,
    posting_count: u64,
    interrupt: &Interrupt,
) -> Result<(), IndexError> {
    let doc_count = tables.docs.len() as u64;
    let mut total = 0u64;
    for (index, term) in tables.terms.iter().enumerate() {
        if index % TERMS_PER_CHECK == 0 {
            interrupt.check()?;
        }
        let bytes = &tables.postings[term.postings.start as usize..term.postings.end as usize];
        let mut list = ByteReader::new(bytes, Section::Postings.name());
        let mut doc: Option<u64> = None;
        for _ in 0..term.df {
            let delta = list.varint()?;
            let next = match doc {
                None => delta,
                Some(_) if delta == 0 => {
                    return Err(list.corrupt("the documents of a term are not in order"));
                }
                Some(previous) => previous.saturating_add(delta),
            };
            if next >= doc_count {
                return Err(list.corrupt("a document number is out of range"));
            }
            doc = Some(next);
            let mask = list.u8()?;
            if mask == 0 || mask > 0b111 {
                return Err(list.corrupt("a field mask is not valid"));
            }
            for _ in 0..mask.count_ones() {
                if list.varint_u32()? == 0 {
                    return Err(list.corrupt("a term count is zero"));
                }
            }
        }
        list.finish()?;
        total += u64::from(term.df);
    }
    if total != posting_count {
        return Err(IndexError::Corrupt {
            section: Section::Postings.name(),
            reason: "the number of postings does not match the total",
        });
    }
    Ok(())
}

fn decode_entities(
    tables: &mut Tables,
    mut entities: ByteReader<'_>,
    limits: &IndexLimits,
) -> Result<(), IndexError> {
    let count = entities.count(MIN_ENTITY)?;
    check_limit("max_entities", count as u64, u64::from(limits.max_entities))?;
    tables.entities.reserve_exact(count);
    for _ in 0..count {
        let kind = EntityKind::from_code(entities.u8()?)
            .ok_or_else(|| entities.corrupt("an entity kind is unknown"))?;
        let key = entities.str()?;
        let raw = entities.str()?;
        let doc = entities.varint_u32()?;
        let block = entities.varint_u32()?;
        let (start, end) = (entities.varint_u32()?, entities.varint_u32()?);
        let text = tables
            .docs
            .get(doc as usize)
            .and_then(|row| {
                row.blocks
                    .start
                    .checked_add(block)
                    .filter(|&at| at < row.blocks.end)
            })
            .and_then(|at| tables.blocks.get(at as usize))
            .map(|row| row.text.get(&tables.text));
        let valid = text
            .is_some_and(|text| start <= end && text.get(start as usize..end as usize).is_some());
        if !valid {
            return Err(entities.corrupt("an entity points outside its block"));
        }
        let row = EntityRow {
            kind,
            key: push_str(&mut tables.strings, key),
            raw: push_str(&mut tables.strings, raw),
            doc,
            block,
            span: start..end,
        };
        if let Some(previous) = tables.entities.last()
            && tables.entity_order(previous) > tables.entity_order(&row)
        {
            return Err(entities.corrupt("the entities are not in order"));
        }
        tables.entities.push(row);
    }
    entities.finish()
}
