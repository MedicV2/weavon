//! A persistent full-text and entity index of a document corpus.
//!
//! The index keeps one record for each document of a corpus. The record
//! holds the path, the SHA-256 of the bytes, the modification time and size,
//! the format, the title and the text blocks with their locators. Over these
//! records it keeps a BM25 inverted index and a table of contract entities.
//!
//! - [`CorpusIndex::search`] ranks documents with BM25F over the title,
//!   heading and body fields, with AND or OR terms, a boost for documents
//!   that hold the query as a phrase, and a snippet of the best block.
//! - [`CorpusIndex::query_entities`] finds defined terms, parties, dates,
//!   amounts and cross-references by their normalized key or a key prefix.
//! - [`IndexBuilder::sync`] and [`CorpusIndex::update`] read again only the
//!   documents whose stamp or content changed, and return [`UpdateStats`].
//! - [`Schema::extract`] finds the fields of a JSON Schema in the text of a
//!   document. Each value has its locator, a missing required field or a
//!   disagreement is reported, and no value is made up.
//! - [`CitationGraph::build`] links the documents that cite each other by
//!   DOI, arXiv identifier or title, with the `[N]` and author and year
//!   citations of each edge, and links each `Section 4.2` to its heading.
//!   It writes JSON and Graphviz DOT.
//! - [`Vault::build`] writes the files of an offline search page of the
//!   corpus, with a sharded inverted index and a page for each document.
//! - [`read_within`] gives the text of a document inside a token budget,
//!   with a locator for each part that it leaves out.
//! - [`IndexStore`] keeps the index in a folder. Writers take an exclusive
//!   lock and replace the file in one atomic rename, so a reader never sees
//!   a partial index.
//!
//! Text goes through NFKC case folding ([`fold`]). Runs of CJK text go
//! through a [`CjkSegmenter`]. [`BigramSegmenter`] needs no data, and
//! [`DictCjkSegmenter`] uses a word list that the caller loads.
//!
//! The index file is version 2 of a format with a magic number, a CRC-32
//! checksum and a table of sections. [`CorpusIndex::open`] checks each count,
//! offset and length against the file and [`IndexLimits`] before it
//! allocates, so a damaged or hostile file gives an [`IndexError`].

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

mod analyze;
mod budget;
mod builder;
mod citations;
mod codec;
mod document;
mod entity;
mod error;
mod fold;
#[rustfmt::skip]
mod fold_table;
mod index;
mod limits;
mod schema;
mod search;
mod segment;
mod store;
mod vault;

pub use budget::{BudgetedRead, ByteCounter, Omission, OmissionKind, TokenCounter, read_within};
pub use builder::{IndexBuilder, UpdateStats};
pub use citations::{
    Citation, CitationGraph, CitationMatch, CrossReference, GraphDocument, Place, Unresolved,
    UnresolvedKind,
};
pub use document::{
    BlockKind, BlockLocator, Corpus, CorpusEntry, DocPath, DocumentText, FileStamp, SourceDocument,
    TextBlock, address,
};
pub use entity::{Entity, EntityKind, extract_entities};
pub use error::IndexError;
pub use fold::fold;
pub use index::{CorpusIndex, DocumentInfo, EntityHit, KeyMatch};
pub use limits::{IndexConfig, IndexLimits, Interrupt};
pub use schema::{Conflict, Evidence, Extraction, FieldValue, Schema};
pub use search::{Bm25Params, Query, QueryMode, SearchHit};
pub use segment::{BigramSegmenter, CjkSegmenter, DictCjkSegmenter, SegmentMode, SegmenterId};
pub use store::IndexStore;
pub use vault::{Vault, VaultFile, VaultOptions};
