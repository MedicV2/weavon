//! An index folder stays valid while writers and readers work on it at the
//! same time, and the last index holds the edits of each writer.

#![allow(clippy::unwrap_used, reason = "a failed step stops the test")]

mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use common::{MemCorpus, source_document, synthetic_corpus};
use weavon_core::CancelToken;
use weavon_core::shared::sha256;
use weavon_index::{
    CorpusIndex, DocPath, IndexBuilder, IndexConfig, IndexError, IndexLimits, IndexStore,
    Interrupt, Query,
};

const WRITERS: usize = 4;
const EDITS: usize = 6;
const READERS: usize = 3;

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("weavon-index-{name}-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    dir
}

fn file_names(dir: &PathBuf) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort_unstable();
    names
}

fn text_of(writer: usize, edit: usize) -> String {
    format!("Writer {writer}\nEdit {edit} of writer {writer} with marker w{writer}e{edit}.")
}

fn check(index: &CorpusIndex) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for info in index.documents() {
        let (writer, edit) = info
            .path()
            .strip_prefix('w')
            .and_then(|rest| rest.split_once("/e"))
            .and_then(|(w, e)| Some((w.parse().ok()?, e.strip_suffix(".txt")?.parse().ok()?)))
            .unwrap();
        assert_eq!(
            info.content_hash(),
            &sha256(text_of(writer, edit).as_bytes())
        );
        paths.insert(info.path().to_owned());
    }
    paths
}

#[test]
fn index_concurrent_writers() {
    let dir = folder("concurrent");
    let store = Arc::new(IndexStore::new(&dir));
    let config = IndexConfig::default();
    let done = Arc::new(AtomicBool::new(false));
    let readers: Vec<_> = (0..READERS)
        .map(|_| {
            let (store, config, done) = (Arc::clone(&store), config.clone(), Arc::clone(&done));
            std::thread::spawn(move || {
                let mut loads = 0usize;
                loop {
                    let finished = done.load(Ordering::Acquire);
                    if let Some(index) = store.load(&config, &Interrupt::none()).unwrap() {
                        check(&index);
                        loads += 1;
                    }
                    if finished {
                        return loads;
                    }
                }
            })
        })
        .collect();
    let writers: Vec<_> = (0..WRITERS)
        .map(|writer| {
            let (store, config) = (Arc::clone(&store), config.clone());
            std::thread::spawn(move || {
                for edit in 0..EDITS {
                    let path = format!("w{writer}/e{edit}.txt");
                    store
                        .edit(&config, &Interrupt::none(), |builder| {
                            builder.insert(source_document(&path, &text_of(writer, edit)))
                        })
                        .unwrap();
                }
                store
                    .edit(&config, &Interrupt::none(), |builder| {
                        assert!(builder.remove(&DocPath::new(format!("w{writer}/e0.txt"))?));
                        Ok(())
                    })
                    .unwrap();
            })
        })
        .collect();
    for writer in writers {
        writer.join().unwrap();
    }
    done.store(true, Ordering::Release);
    for reader in readers {
        assert!(reader.join().unwrap() >= 1);
    }
    let last = store.load(&config, &Interrupt::none()).unwrap().unwrap();
    let expected: BTreeSet<String> = (0..WRITERS)
        .flat_map(|writer| (1..EDITS).map(move |edit| format!("w{writer}/e{edit}.txt")))
        .collect();
    assert_eq!(check(&last), expected);
    let mut builder = IndexBuilder::new(config.clone());
    for path in &expected {
        let (writer, edit) = (path[1..2].parse().unwrap(), path[4..5].parse().unwrap());
        builder
            .insert(source_document(path, &text_of(writer, edit)))
            .unwrap();
    }
    let fresh = builder.encode(&Interrupt::none()).unwrap();
    assert_eq!(std::fs::read(store.index_path()).unwrap(), fresh);
    assert_eq!(file_names(&dir), ["index.lock", "index.wvidx"]);
}

#[test]
fn a_failed_edit_keeps_the_committed_index_and_leaves_no_file() {
    let dir = folder("failed-edit");
    let store = IndexStore::new(&dir);
    let config = IndexConfig::default();
    store
        .edit(&config, &Interrupt::none(), |builder| {
            builder.insert(source_document("a.txt", "A\nalpha"))
        })
        .unwrap();
    let before = std::fs::read(store.index_path()).unwrap();
    let result: Result<(), IndexError> = store.edit(&config, &Interrupt::none(), |builder| {
        builder.insert(source_document("b.txt", "B\nbeta"))?;
        Err(IndexError::Cancelled)
    });
    assert!(matches!(result, Err(IndexError::Cancelled)));
    assert_eq!(std::fs::read(store.index_path()).unwrap(), before);
    assert_eq!(file_names(&dir), ["index.lock", "index.wvidx"]);
}

#[test]
fn a_writer_deletes_the_temporary_files_of_a_stopped_writer() {
    let dir = folder("stale-temp");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("index.wvidx.00000000deadbeef.tmp"), b"partial").unwrap();
    std::fs::write(dir.join("notes.txt"), b"keep").unwrap();
    let store = IndexStore::new(&dir);
    store
        .edit(&IndexConfig::default(), &Interrupt::none(), |builder| {
            builder.insert(source_document("a.txt", "A\nalpha"))
        })
        .unwrap();
    assert_eq!(file_names(&dir), ["index.lock", "index.wvidx", "notes.txt"]);
}

#[test]
fn an_edit_that_changes_nothing_does_not_write() {
    let dir = folder("no-change");
    let store = IndexStore::new(&dir);
    let config = IndexConfig::default();
    let mut corpus = MemCorpus::from_texts(&synthetic_corpus(20, 1));
    let stats = store
        .update(&mut corpus, &config, &Interrupt::none())
        .unwrap();
    assert_eq!(stats.added, 20);
    let before = std::fs::metadata(store.index_path()).unwrap();
    let stats = store
        .update(&mut corpus, &config, &Interrupt::none())
        .unwrap();
    assert_eq!(stats.unchanged, 20);
    let after = std::fs::metadata(store.index_path()).unwrap();
    assert_eq!(after.modified().unwrap(), before.modified().unwrap());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(after.ino(), before.ino());
    }
}

#[test]
fn a_missing_index_loads_as_none_and_a_damaged_one_needs_a_rebuild() {
    let dir = folder("damaged");
    let store = IndexStore::new(&dir);
    let config = IndexConfig::default();
    assert!(store.load(&config, &Interrupt::none()).unwrap().is_none());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(store.index_path(), b"not an index").unwrap();
    assert!(matches!(
        store.load(&config, &Interrupt::none()),
        Err(IndexError::NotAnIndex)
    ));
    let mut corpus = MemCorpus::from_texts(&synthetic_corpus(5, 2));
    assert!(matches!(
        store.update(&mut corpus, &config, &Interrupt::none()),
        Err(IndexError::NotAnIndex)
    ));
    let stats = store
        .rebuild(&mut corpus, &config, &Interrupt::none())
        .unwrap();
    assert_eq!(stats.added, 5);
    assert_eq!(
        store
            .load(&config, &Interrupt::none())
            .unwrap()
            .unwrap()
            .len(),
        5
    );
}

#[test]
fn a_file_over_the_size_limit_is_refused_before_it_is_read() {
    let dir = folder("too-large");
    let store = IndexStore::new(&dir);
    let config = IndexConfig::default();
    let mut corpus = MemCorpus::from_texts(&synthetic_corpus(5, 2));
    store
        .update(&mut corpus, &config, &Interrupt::none())
        .unwrap();
    let mut small = config.clone();
    small.limits.max_index_bytes = 64;
    match store.load(&small, &Interrupt::none()) {
        Err(IndexError::LimitExceeded { limit, max, .. }) => {
            assert_eq!((limit, max), ("max_index_bytes", 64))
        }
        other => panic!("{other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn a_link_at_the_lock_or_the_index_path_is_refused() {
    let dir = folder("links");
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("target");
    std::fs::write(&target, b"").unwrap();
    std::os::unix::fs::symlink(&target, dir.join("index.lock")).unwrap();
    let store = IndexStore::new(&dir);
    let config = IndexConfig::default();
    assert!(matches!(
        store.edit(&config, &Interrupt::none(), |_| Ok(())),
        Err(IndexError::Io(_))
    ));
    std::fs::remove_file(dir.join("index.lock")).unwrap();
    std::os::unix::fs::symlink(&target, store.index_path()).unwrap();
    assert!(matches!(
        store.load(&config, &Interrupt::none()),
        Err(IndexError::Io(_))
    ));
    assert_eq!(std::fs::read(&target).unwrap(), b"");
}

fn cancelled() -> Interrupt {
    let token = CancelToken::new();
    token.cancel();
    Interrupt::none().with_cancel(token)
}

fn store_with_one_document(name: &str) -> (PathBuf, IndexStore, Vec<u8>) {
    let dir = folder(name);
    let store = IndexStore::new(&dir);
    store
        .edit(&IndexConfig::default(), &Interrupt::none(), |builder| {
            builder.insert(source_document("a.txt", "A\nalpha"))
        })
        .unwrap();
    let committed = std::fs::read(store.index_path()).unwrap();
    (dir, store, committed)
}

#[test]
fn a_cancelled_rebuild_or_edit_keeps_the_committed_index() {
    let (dir, store, committed) = store_with_one_document("cancelled-commit");
    let config = IndexConfig::default();
    let mut empty = MemCorpus::default();
    assert!(matches!(
        store.rebuild(&mut empty, &config, &cancelled()),
        Err(IndexError::Cancelled)
    ));
    assert!(matches!(
        store.edit(&config, &cancelled(), |builder| {
            builder.remove(&DocPath::new("a.txt")?);
            Ok(())
        }),
        Err(IndexError::Cancelled)
    ));
    let token = CancelToken::new();
    let late = Interrupt::none().with_cancel(token.clone());
    assert!(matches!(
        store.edit(&config, &late, |builder| {
            builder.remove(&DocPath::new("a.txt")?);
            token.cancel();
            Ok(())
        }),
        Err(IndexError::Cancelled)
    ));
    assert_eq!(std::fs::read(store.index_path()).unwrap(), committed);
    assert_eq!(file_names(&dir), ["index.lock", "index.wvidx"]);
}

#[test]
fn a_writer_keeps_files_that_only_look_like_its_temporary_files() {
    let dir = folder("temp-names");
    std::fs::create_dir_all(&dir).unwrap();
    let kept = [
        "index.wvidx.backup.tmp",
        "index.wvidx.FEDCBA9876543210.tmp",
        "index.wvidx.0123.tmp",
        "index.wvidx.00000000deadbeef0.tmp",
        "index.wvidx..tmp",
    ];
    for name in kept {
        std::fs::write(dir.join(name), b"keep").unwrap();
    }
    let store = IndexStore::new(&dir);
    let config = IndexConfig::default();
    for stale in [
        "index.wvidx.00000000deadbeef.tmp",
        "index.wvidx.0123456789abcdef.tmp",
    ] {
        std::fs::write(dir.join(stale), b"partial").unwrap();
        let result: Result<(), IndexError> =
            store.edit(&config, &Interrupt::none(), |_| Err(IndexError::Cancelled));
        assert!(matches!(result, Err(IndexError::Cancelled)));
        assert!(!dir.join(stale).exists(), "{stale}");
    }
    store
        .rebuild(&mut MemCorpus::default(), &config, &Interrupt::none())
        .unwrap();
    let mut expected: Vec<&str> = kept.to_vec();
    expected.extend(["index.lock", "index.wvidx"]);
    expected.sort_unstable();
    assert_eq!(file_names(&dir), expected);
}

#[test]
fn a_rebuild_does_not_read_the_committed_index() {
    let (_dir, store, committed) = store_with_one_document("rebuild-small");
    let empty = IndexBuilder::new(IndexConfig::default())
        .encode(&Interrupt::none())
        .unwrap();
    assert!(committed.len() > empty.len());
    let small = IndexConfig {
        limits: IndexLimits {
            max_index_bytes: empty.len() as u64,
            ..IndexLimits::default()
        },
        ..IndexConfig::default()
    };
    let stats = store
        .rebuild(&mut MemCorpus::default(), &small, &Interrupt::none())
        .unwrap();
    assert_eq!(stats.removed, 0);
    assert_eq!(std::fs::read(store.index_path()).unwrap(), empty);
}

#[test]
fn a_writer_that_waits_for_the_lock_stops_at_its_interrupt() {
    let (_dir, store, committed) = store_with_one_document("lock-wait");
    let store = Arc::new(store);
    let config = IndexConfig::default();
    let (held_tx, held_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let holder = {
        let (store, config) = (Arc::clone(&store), config.clone());
        std::thread::spawn(move || {
            store.edit(&config, &Interrupt::none(), |builder| {
                held_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                builder.insert(source_document("b.txt", "B\nbeta"))
            })
        })
    };
    held_rx.recv().unwrap();
    let (result_tx, result_rx) = mpsc::channel();
    let waiter = {
        let (store, config) = (Arc::clone(&store), config.clone());
        std::thread::spawn(move || {
            let result = store.edit(&config, &cancelled(), |_| Ok(()));
            result_tx.send(result).unwrap();
        })
    };
    let waited = result_rx.recv_timeout(Duration::from_secs(30));
    assert_eq!(std::fs::read(store.index_path()).unwrap(), committed);
    release_tx.send(()).unwrap();
    holder.join().unwrap().unwrap();
    assert!(
        matches!(waited, Ok(Err(IndexError::Cancelled))),
        "a writer behind a held lock gave {waited:?}"
    );
    waiter.join().unwrap();
}

#[test]
fn a_new_token_limit_needs_a_rebuild() {
    let dir = folder("token-limit");
    let store = IndexStore::new(&dir);
    let limit = |max_token_bytes| IndexConfig {
        limits: IndexLimits {
            max_token_bytes,
            ..IndexLimits::default()
        },
        ..IndexConfig::default()
    };
    let mut corpus = MemCorpus::default();
    corpus.put("a.txt", "Fruit\napple", 1);
    store
        .update(&mut corpus, &limit(4), &Interrupt::none())
        .unwrap();
    let wide = limit(64);
    match store.update(&mut corpus, &wide, &Interrupt::none()) {
        Err(IndexError::TokenLimitMismatch { index, given }) => assert_eq!((index, given), (4, 64)),
        other => panic!("{other:?}"),
    }
    store
        .rebuild(&mut corpus, &wide, &Interrupt::none())
        .unwrap();
    let index = store.load(&wide, &Interrupt::none()).unwrap().unwrap();
    let hits = index
        .search(&Query::new("apple"), &Interrupt::none())
        .unwrap();
    assert_eq!(hits.len(), 1);
}
