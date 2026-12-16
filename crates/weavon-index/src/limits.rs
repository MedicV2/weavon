use std::sync::Arc;
use std::time::Instant;

use weavon_core::{CancelToken, Context};

use crate::error::IndexError;
use crate::segment::{BigramSegmenter, CjkSegmenter};

/// The limits that bound the memory and the work of the index.
///
/// [`CorpusIndex::open`](crate::CorpusIndex::open) checks each count of a
/// file against these limits before it allocates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexLimits {
    /// The most documents in one index.
    pub max_documents: u32,
    /// The most bytes that a [`Corpus`](crate::Corpus) reads for one document.
    pub max_document_bytes: u64,
    /// The most bytes of extracted text in one document.
    pub max_text_bytes: u64,
    /// The most blocks in one document.
    pub max_blocks: u32,
    /// The most bytes in one token. A longer token is not indexed, and a
    /// longer CJK query token becomes its pairs or its characters. The index
    /// records this limit and opens only with the same limit.
    pub max_token_bytes: u32,
    /// The most distinct terms in one index.
    pub max_terms: u32,
    /// The most postings in one index, one for each term of each document.
    pub max_postings: u64,
    /// The most entities in one index.
    pub max_entities: u32,
    /// The most distinct terms in one query.
    pub max_query_terms: u32,
    /// The most results of one query.
    pub max_results: u32,
    /// The most bytes of one index file. The format holds at most `u32::MAX` bytes.
    pub max_index_bytes: u64,
}

impl Default for IndexLimits {
    fn default() -> Self {
        IndexLimits {
            max_documents: 1_000_000,
            max_document_bytes: 256 << 20,
            max_text_bytes: 64 << 20,
            max_blocks: 1_000_000,
            max_token_bytes: 64,
            max_terms: 50_000_000,
            max_postings: 1_000_000_000,
            max_entities: 50_000_000,
            max_query_terms: 64,
            max_results: 10_000,
            max_index_bytes: 2 << 30,
        }
    }
}

pub(crate) fn check_limit(limit: &'static str, value: u64, max: u64) -> Result<(), IndexError> {
    if value > max {
        return Err(IndexError::LimitExceeded { limit, value, max });
    }
    Ok(())
}

/// The segmenter and the limits of an index.
///
/// An index records the [`SegmenterId`](crate::SegmenterId) of its
/// segmenter. A file opens only with a segmenter of the same id.
#[derive(Clone)]
pub struct IndexConfig {
    /// The segmenter of CJK runs.
    pub segmenter: Arc<dyn CjkSegmenter>,
    /// The limits.
    pub limits: IndexLimits,
}

impl IndexConfig {
    /// Returns a config with `segmenter` and the default limits.
    pub fn new(segmenter: Arc<dyn CjkSegmenter>) -> Self {
        IndexConfig {
            segmenter,
            limits: IndexLimits::default(),
        }
    }
}

impl Default for IndexConfig {
    /// Returns a config with [`BigramSegmenter`] and the default limits.
    fn default() -> Self {
        IndexConfig::new(Arc::new(BigramSegmenter))
    }
}

impl std::fmt::Debug for IndexConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndexConfig")
            .field("segmenter", &self.segmenter.id().label())
            .field("limits", &self.limits)
            .finish()
    }
}

/// A cancel token and a deadline that stop a long index operation.
///
/// The index checks both at each document of a build, at every 4096 terms
/// of a file check, and at each term and each ranked document of a query. It
/// uses the same hooks as a conversion, [`CancelToken`] and
/// [`Context::check_deadline_at`].
#[derive(Debug, Clone, Default)]
pub struct Interrupt {
    cancel: Option<CancelToken>,
    deadline: Option<Instant>,
}

impl Interrupt {
    /// Returns an interrupt that never stops an operation.
    pub fn none() -> Self {
        Interrupt::default()
    }

    /// Sets the cancel token.
    #[must_use]
    pub fn with_cancel(mut self, token: CancelToken) -> Self {
        self.cancel = Some(token);
        self
    }

    /// Sets the deadline.
    #[must_use]
    pub fn with_deadline(mut self, deadline: Instant) -> Self {
        self.deadline = Some(deadline);
        self
    }

    /// Returns [`IndexError::Cancelled`] after the token is cancelled and
    /// [`IndexError::Timeout`] after the deadline.
    pub fn check(&self) -> Result<(), IndexError> {
        if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            return Err(IndexError::Cancelled);
        }
        Context::check_deadline_at(self.deadline).map_err(|_| IndexError::Timeout)
    }
}
