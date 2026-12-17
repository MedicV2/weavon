mod decode;

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ops::Range;

use crate::analyze::Analyzer;
use crate::builder::{AnalyzedDoc, FieldTf, IndexBuilder, StoredBlock, StoredEntity, UpdateStats};
use crate::codec::EntityOrder;
use crate::codec::bytes::ByteReader;
use crate::document::{
    BlockKind, BlockLocator, Corpus, DocPath, DocumentText, FileStamp, TextBlock,
};
use crate::entity::{Entity, EntityKind, key_text};
use crate::error::IndexError;
use crate::limits::{IndexConfig, Interrupt};
use crate::search::{Query, SearchHit, search};
use crate::segment::SegmenterId;

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Str {
    start: u32,
    len: u32,
}

impl Str {
    pub(crate) fn get(self, pool: &str) -> &str {
        let start = self.start as usize;
        pool.get(start..start + self.len as usize)
            .unwrap_or_default()
    }
}

pub(crate) struct DocRow {
    pub(crate) path: DocPath,
    pub(crate) content_hash: [u8; 32],
    pub(crate) stamp: FileStamp,
    pub(crate) format: Str,
    pub(crate) title: Str,
    pub(crate) tokens: u32,
    pub(crate) blocks: Range<u32>,
}

pub(crate) struct BlockRow {
    pub(crate) kind: BlockKind,
    pub(crate) locator: Str,
    pub(crate) text: Str,
    pub(crate) source_span: Option<Range<u64>>,
}

pub(crate) struct TermRow {
    pub(crate) text: Str,
    pub(crate) df: u32,
    pub(crate) postings: Range<u32>,
}

pub(crate) struct EntityRow {
    pub(crate) kind: EntityKind,
    pub(crate) key: Str,
    pub(crate) raw: Str,
    pub(crate) doc: u32,
    pub(crate) block: u32,
    pub(crate) span: Range<u32>,
}

pub(crate) struct Tables {
    pub(crate) segmenter: SegmenterId,
    pub(crate) docs: Vec<DocRow>,
    pub(crate) blocks: Vec<BlockRow>,
    pub(crate) strings: String,
    pub(crate) text: String,
    pub(crate) terms: Vec<TermRow>,
    pub(crate) term_text: String,
    pub(crate) postings: Vec<u8>,
    pub(crate) entities: Vec<EntityRow>,
    pub(crate) total_tokens: u64,
}

impl Tables {
    fn entity_order<'a>(&'a self, row: &EntityRow) -> EntityOrder<'a> {
        EntityOrder {
            kind: row.kind,
            key: row.key.get(&self.strings),
            doc: row.doc,
            block: row.block,
            start: u64::from(row.span.start),
            end: u64::from(row.span.end),
            raw: row.raw.get(&self.strings),
        }
    }
}

/// An index that a file or an [`IndexBuilder`] gave. It answers queries.
pub struct CorpusIndex {
    pub(crate) config: IndexConfig,
    pub(crate) analyzer: Analyzer,
    pub(crate) tables: Tables,
}

/// How [`CorpusIndex::query_entities`] compares keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyMatch {
    /// The key equals the folded query key.
    Exact,
    /// The key starts with the folded query key.
    Prefix,
}

/// The record of one document of an index.
#[derive(Clone, Copy)]
pub struct DocumentInfo<'a> {
    index: &'a CorpusIndex,
    row: &'a DocRow,
}

/// An entity that [`CorpusIndex::query_entities`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityHit<'a> {
    /// The kind.
    pub kind: EntityKind,
    /// The normalized key.
    pub key: &'a str,
    /// The text as the document writes it.
    pub raw: &'a str,
    /// The path of the document.
    pub path: &'a str,
    /// The locator of the block.
    pub locator: &'a str,
    /// The byte range of the raw text in the text of the block.
    pub span: Range<usize>,
}

impl CorpusIndex {
    /// Checks and opens the bytes of an index file.
    ///
    /// # Errors
    ///
    /// [`IndexError::NotAnIndex`], [`IndexError::UnsupportedVersion`],
    /// [`IndexError::UnsupportedFlags`], [`IndexError::ChecksumMismatch`],
    /// [`IndexError::Corrupt`] or [`IndexError::LimitExceeded`] for a file
    /// that is not valid, [`IndexError::SegmenterMismatch`] or
    /// [`IndexError::TokenLimitMismatch`] when the file was made with a
    /// different segmenter or token limit, or the interrupt. It checks the
    /// segmenter and the token limit before it reads the tables.
    pub fn open(
        bytes: &[u8],
        config: &IndexConfig,
        interrupt: &Interrupt,
    ) -> Result<Self, IndexError> {
        let tables = decode::decode(bytes, config, interrupt)?;
        Ok(CorpusIndex {
            analyzer: Analyzer::new(config),
            config: config.clone(),
            tables,
        })
    }

    /// Returns the number of documents.
    pub fn len(&self) -> usize {
        self.tables.docs.len()
    }

    /// Returns `true` when the index has no document.
    pub fn is_empty(&self) -> bool {
        self.tables.docs.is_empty()
    }

    /// Returns the number of distinct terms.
    pub fn term_count(&self) -> usize {
        self.tables.terms.len()
    }

    /// Returns the identity of the segmenter of the index.
    pub fn segmenter(&self) -> &SegmenterId {
        &self.tables.segmenter
    }

    /// Returns the documents in path order.
    pub fn documents(&self) -> impl ExactSizeIterator<Item = DocumentInfo<'_>> {
        self.tables
            .docs
            .iter()
            .map(|row| DocumentInfo { index: self, row })
    }

    /// Returns the document `path`.
    pub fn document(&self, path: &str) -> Option<DocumentInfo<'_>> {
        let found = self
            .tables
            .docs
            .binary_search_by(|row| row.path.as_str().cmp(path))
            .ok()?;
        self.tables
            .docs
            .get(found)
            .map(|row| DocumentInfo { index: self, row })
    }

    /// Ranks the documents for `query`.
    ///
    /// # Errors
    ///
    /// [`IndexError::InvalidParameter`] for a ranking parameter out of
    /// range, [`IndexError::LimitExceeded`] for a query with more distinct terms
    /// than [`IndexLimits::max_query_terms`](crate::IndexLimits::max_query_terms),
    /// or the interrupt.
    pub fn search(
        &self,
        query: &Query<'_>,
        interrupt: &Interrupt,
    ) -> Result<Vec<SearchHit<'_>>, IndexError> {
        search(self, query, interrupt)
    }

    /// Finds the entities of `kind` whose key equals, or starts with, the
    /// folded form of `key`. The hits are in key order, then path order.
    pub fn query_entities(&self, kind: EntityKind, key: &str, how: KeyMatch) -> Vec<EntityHit<'_>> {
        let key = key_text(key);
        let tables = &self.tables;
        let probe = |row: &EntityRow| (row.kind, row.key.get(&tables.strings));
        let entities = &tables.entities;
        let start = entities.partition_point(|row| probe(row) < (kind, key.as_str()));
        let end = start
            + entities[start..].partition_point(|row| {
                let (row_kind, row_key) = probe(row);
                row_kind == kind
                    && match how {
                        KeyMatch::Exact => row_key == key,
                        KeyMatch::Prefix => row_key.starts_with(&key),
                    }
            });
        entities[start..end]
            .iter()
            .map(|row| self.entity_hit(row))
            .collect()
    }

    fn entity_hit(&self, row: &EntityRow) -> EntityHit<'_> {
        let tables = &self.tables;
        let doc = &tables.docs[row.doc as usize];
        let block = &tables.blocks[(doc.blocks.start + row.block) as usize];
        EntityHit {
            kind: row.kind,
            key: row.key.get(&tables.strings),
            raw: row.raw.get(&tables.strings),
            path: doc.path.as_str(),
            locator: block.locator.get(&tables.strings),
            span: row.span.start as usize..row.span.end as usize,
        }
    }

    /// Returns a builder with the documents of the index, without reading
    /// any of them again.
    pub fn to_builder(&self) -> IndexBuilder {
        IndexBuilder::with_docs(self.config.clone(), self.analyzed_docs())
    }

    /// Makes an index equal to `corpus` with [`IndexBuilder::sync`] and
    /// returns it with what changed.
    ///
    /// # Errors
    ///
    /// The errors of [`IndexBuilder::sync`] and [`IndexBuilder::build`].
    pub fn update(
        &self,
        corpus: &mut dyn Corpus,
        interrupt: &Interrupt,
    ) -> Result<(CorpusIndex, UpdateStats), IndexError> {
        let mut builder = self.to_builder();
        let stats = builder.sync(corpus, interrupt)?;
        Ok((builder.build(interrupt)?, stats))
    }

    pub(crate) fn term(&self, term: &str) -> Option<&TermRow> {
        let terms = &self.tables.terms;
        let found = terms
            .binary_search_by(|row| row.text.get(&self.tables.term_text).cmp(term))
            .ok()?;
        terms.get(found)
    }

    pub(crate) fn postings(&self, term: &TermRow) -> Postings<'_> {
        let bytes = self
            .tables
            .postings
            .get(term.postings.start as usize..term.postings.end as usize)
            .unwrap_or_default();
        Postings {
            reader: ByteReader::new(bytes, "postings"),
            left: term.df,
            doc: None,
        }
    }

    pub(crate) fn doc_blocks(&self, doc: u32) -> &[BlockRow] {
        let range = &self.tables.docs[doc as usize].blocks;
        &self.tables.blocks[range.start as usize..range.end as usize]
    }

    fn analyzed_docs(&self) -> BTreeMap<DocPath, AnalyzedDoc> {
        let tables = &self.tables;
        let mut docs: Vec<AnalyzedDoc> = tables
            .docs
            .iter()
            .map(|row| AnalyzedDoc {
                stamp: row.stamp,
                content_hash: row.content_hash,
                format: row.format.get(&tables.strings).to_owned(),
                title: row.title.get(&tables.strings).to_owned(),
                blocks: tables.blocks[row.blocks.start as usize..row.blocks.end as usize]
                    .iter()
                    .map(|block| StoredBlock {
                        kind: block.kind,
                        locator: block.locator.get(&tables.strings).to_owned(),
                        text: block.text.get(&tables.text).to_owned(),
                        source_span: block.source_span.clone(),
                    })
                    .collect(),
                terms: Vec::new(),
                tokens: row.tokens,
                entities: Vec::new(),
            })
            .collect();
        for term in &tables.terms {
            let text: Box<str> = term.text.get(&tables.term_text).into();
            for (doc, tf) in self.postings(term) {
                docs[doc as usize].terms.push((text.clone(), tf));
            }
        }
        for row in &tables.entities {
            docs[row.doc as usize].entities.push(StoredEntity {
                block: row.block,
                entity: Entity {
                    kind: row.kind,
                    key: row.key.get(&tables.strings).to_owned(),
                    raw: row.raw.get(&tables.strings).to_owned(),
                    span: row.span.start as usize..row.span.end as usize,
                },
            });
        }
        tables
            .docs
            .iter()
            .zip(docs)
            .map(|(row, doc)| (row.path.clone(), doc))
            .collect()
    }
}

impl std::fmt::Debug for CorpusIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CorpusIndex")
            .field("documents", &self.len())
            .field("terms", &self.term_count())
            .field("segmenter", &self.tables.segmenter.label())
            .finish_non_exhaustive()
    }
}

pub(crate) struct Postings<'a> {
    reader: ByteReader<'a>,
    left: u32,
    doc: Option<u32>,
}

impl Iterator for Postings<'_> {
    type Item = (u32, FieldTf);

    fn next(&mut self) -> Option<Self::Item> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        let delta = self.reader.varint_u32().ok()?;
        let doc = self.doc.map_or(delta, |previous| previous + delta);
        self.doc = Some(doc);
        let mask = self.reader.u8().ok()?;
        let mut tf = FieldTf::default();
        for kind in BlockKind::ALL {
            if mask & 1 << kind.code() != 0 {
                tf[kind] = self.reader.varint_u32().ok()?;
            }
        }
        Some((doc, tf))
    }
}

impl<'a> DocumentInfo<'a> {
    /// Returns the path.
    pub fn path(&self) -> &'a str {
        self.row.path.as_str()
    }

    /// Returns the SHA-256 of the bytes of the file.
    pub fn content_hash(&self) -> &'a [u8; 32] {
        &self.row.content_hash
    }

    /// Returns the stamp of the file.
    pub fn stamp(&self) -> FileStamp {
        self.row.stamp
    }

    /// Returns the format label.
    pub fn format(&self) -> &'a str {
        self.row.format.get(&self.index.tables.strings)
    }

    /// Returns the title.
    pub fn title(&self) -> &'a str {
        self.row.title.get(&self.index.tables.strings)
    }

    /// Returns the number of indexed tokens.
    pub fn token_count(&self) -> u32 {
        self.row.tokens
    }

    /// Returns the format, the title and the blocks, for the functions that
    /// read one document, such as [`read_within`](crate::read_within).
    pub fn text(&self) -> DocumentText {
        DocumentText {
            format: self.format().to_owned(),
            title: self.title().to_owned(),
            blocks: self
                .blocks()
                .map(|(kind, locator, text, source_span)| TextBlock {
                    kind,
                    locator: BlockLocator(locator.to_owned()),
                    text: text.to_owned(),
                    source_span,
                })
                .collect(),
        }
    }

    /// Returns the field, the locator, the text and the source span of each block.
    pub fn blocks(
        &self,
    ) -> impl Iterator<Item = (BlockKind, &'a str, &'a str, Option<Range<u64>>)> + 'a {
        let tables = &self.index.tables;
        tables.blocks[self.row.blocks.start as usize..self.row.blocks.end as usize]
            .iter()
            .map(|block| {
                (
                    block.kind,
                    block.locator.get(&tables.strings),
                    block.text.get(&tables.text),
                    block.source_span.clone(),
                )
            })
    }
}

impl std::fmt::Debug for DocumentInfo<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentInfo")
            .field("path", &self.path())
            .field("format", &self.format())
            .field("title", &self.title())
            .finish_non_exhaustive()
    }
}

impl PartialEq for DocumentInfo<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.row, other.row)
    }
}

pub(crate) fn compare_scores(a: (f32, u32), b: (f32, u32)) -> Ordering {
    b.0.total_cmp(&a.0).then(a.1.cmp(&b.1))
}
