//! An update reads and extracts only the documents whose stamp changed, and
//! gives the same index as a new build of the corpus.

#![allow(clippy::unwrap_used, reason = "a failed step stops the test")]

mod common;

use common::{MemCorpus, synthetic_corpus};
use weavon_index::{
    CorpusIndex, DocPath, IndexBuilder, IndexConfig, IndexError, Interrupt, Query, UpdateStats,
};

const FILES: usize = 400;

fn fresh_bytes(corpus: &mut MemCorpus) -> Vec<u8> {
    let mut builder = IndexBuilder::new(IndexConfig::default());
    builder.sync(corpus, &Interrupt::none()).unwrap();
    builder.encode(&Interrupt::none()).unwrap()
}

fn first_build() -> (MemCorpus, CorpusIndex) {
    let mut corpus = MemCorpus::from_texts(&synthetic_corpus(FILES, 5));
    let mut builder = IndexBuilder::new(IndexConfig::default());
    let stats = builder.sync(&mut corpus, &Interrupt::none()).unwrap();
    assert_eq!(
        stats,
        UpdateStats {
            added: FILES as u32,
            ..UpdateStats::default()
        }
    );
    (corpus, builder.build(&Interrupt::none()).unwrap())
}

fn encode(index: &CorpusIndex) -> Vec<u8> {
    index.to_builder().encode(&Interrupt::none()).unwrap()
}

#[test]
fn editing_ten_files_updates_exactly_those_ten() {
    let (mut corpus, index) = first_build();
    let edited: Vec<String> = corpus.files.keys().step_by(FILES / 10).cloned().collect();
    assert_eq!(edited.len(), 10);
    for (n, path) in edited.iter().enumerate() {
        corpus.put(
            path,
            &format!("Edited {n}\nThe zyxwvut clause of edit number {n}."),
            2,
        );
    }
    corpus.reset_counts();
    let (updated, stats) = index.update(&mut corpus, &Interrupt::none()).unwrap();
    assert_eq!(
        stats,
        UpdateStats {
            added: 0,
            updated: 10,
            unchanged: FILES as u32 - 10,
            removed: 0
        }
    );
    assert_eq!((corpus.reads, corpus.extracts), (10, 10));
    let hits = updated
        .search(&Query::new("zyxwvut"), &Interrupt::none())
        .unwrap();
    let mut found: Vec<&str> = hits.iter().map(|hit| hit.path).collect();
    found.sort_unstable();
    assert_eq!(found, edited);
    for path in &edited {
        assert_eq!(updated.document(path).unwrap().stamp().mtime_secs, 2);
    }
    assert_eq!(encode(&updated), fresh_bytes(&mut corpus));
}

#[test]
fn a_new_time_with_the_same_bytes_reads_the_file_but_does_not_extract_it() {
    let (mut corpus, index) = first_build();
    let path = corpus.files.keys().next().unwrap().clone();
    let text = String::from_utf8(corpus.files[&path].bytes.clone()).unwrap();
    corpus.put(&path, &text, 9);
    corpus.reset_counts();
    let (updated, stats) = index.update(&mut corpus, &Interrupt::none()).unwrap();
    assert_eq!(stats.unchanged, FILES as u32);
    assert_eq!((corpus.reads, corpus.extracts), (1, 0));
    assert_eq!(updated.document(&path).unwrap().stamp().mtime_secs, 9);
    assert_eq!(encode(&updated), fresh_bytes(&mut corpus));
}

#[test]
fn added_and_removed_files_are_counted() {
    let (mut corpus, index) = first_build();
    let gone: Vec<String> = corpus.files.keys().take(3).cloned().collect();
    for path in &gone {
        corpus.files.remove(path);
    }
    corpus.put("new/one.txt", "One\nfirst new file", 3);
    corpus.put("new/two.txt", "Two\nsecond new file", 3);
    corpus.reset_counts();
    let (updated, stats) = index.update(&mut corpus, &Interrupt::none()).unwrap();
    assert_eq!(
        stats,
        UpdateStats {
            added: 2,
            updated: 0,
            unchanged: FILES as u32 - 3,
            removed: 3
        }
    );
    assert_eq!((corpus.reads, corpus.extracts), (2, 2));
    assert!(gone.iter().all(|path| updated.document(path).is_none()));
    assert_eq!(updated.len(), FILES - 1);
    assert_eq!(encode(&updated), fresh_bytes(&mut corpus));
}

#[test]
fn a_second_update_with_no_change_reads_nothing() {
    let (mut corpus, index) = first_build();
    corpus.reset_counts();
    let (updated, stats) = index.update(&mut corpus, &Interrupt::none()).unwrap();
    assert_eq!(
        stats,
        UpdateStats {
            unchanged: FILES as u32,
            ..UpdateStats::default()
        }
    );
    assert_eq!((corpus.reads, corpus.extracts), (0, 0));
    assert_eq!(encode(&updated), encode(&index));
}

#[test]
fn a_corpus_that_lists_a_path_two_times_is_refused() {
    struct Twice;
    impl weavon_index::Corpus for Twice {
        fn list(&mut self) -> Result<Vec<weavon_index::CorpusEntry>, IndexError> {
            let entry = weavon_index::CorpusEntry {
                path: DocPath::new("a.txt")?,
                stamp: weavon_index::FileStamp::default(),
            };
            Ok(vec![entry.clone(), entry])
        }
        fn read(&mut self, _: &DocPath, _: u64) -> Result<Vec<u8>, IndexError> {
            Ok(Vec::new())
        }
        fn extract(
            &mut self,
            _: &DocPath,
            _: &[u8],
        ) -> Result<weavon_index::DocumentText, IndexError> {
            Ok(weavon_index::DocumentText::default())
        }
    }
    let mut builder = IndexBuilder::new(IndexConfig::default());
    match builder.sync(&mut Twice, &Interrupt::none()) {
        Err(IndexError::DuplicatePath(path)) => assert_eq!(path, "a.txt"),
        other => panic!("{other:?}"),
    }
    assert!(builder.is_empty());
}

#[test]
fn a_document_path_must_be_a_clean_relative_path() {
    for path in ["", "/abs", "a//b", "./a", "a/../b", "a\\b", "a\u{0}b", "a/"] {
        assert!(
            matches!(DocPath::new(path), Err(IndexError::InvalidPath(_))),
            "{path:?}"
        );
    }
    for path in ["a", "a/b.txt", "docs/中文.md", ".hidden/x"] {
        assert_eq!(DocPath::new(path).unwrap().as_str(), path);
    }
}
