//! Builds an index of a synthetic corpus of 10,166 documents, then times
//! 1,000 queries, 1,000 entity lookups, a file open and an update of 10
//! documents.
//!
//! ```sh
//! cargo run --release -p weavon-index --example bench_index -- [--dict] [--runs N]
//! ```
//!
//! `--dict` uses `DictCjkSegmenter` with the words of the generator in
//! place of `BigramSegmenter`. Each query looks for one known document. It
//! is 3 to 5 words, or 2 or 3 CJK words, copied from a block of that
//! document. Recall at 10 is the share of queries whose document is in the
//! top 10, and MRR is the mean of `1 / rank`. Other documents can hold the
//! same text, so the report also gives these numbers for the queries whose
//! text is in one document only, and the share of queries whose first hit
//! holds the query text.

#[path = "../tests/common/mod.rs"]
mod common;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{MemCorpus, SplitMix64, cjk_dictionary, synthetic_corpus};
use weavon_index::{
    CjkSegmenter, CorpusIndex, DictCjkSegmenter, EntityKind, IndexBuilder, IndexConfig, IndexError,
    Interrupt, KeyMatch, Query,
};

const DOCUMENTS: usize = 10_166;
const QUERIES: usize = 1_000;
const SEED: u64 = 2026;

struct Run {
    build: Duration,
    encode: Duration,
    open: Duration,
    bytes: usize,
    terms: usize,
    queries: Vec<Duration>,
    entities: Vec<Duration>,
    update: Duration,
    ranks: Vec<Option<usize>>,
    first_holds: Vec<bool>,
}

struct Group {
    name: &'static str,
    member: fn(&KnownItem) -> bool,
}

struct KnownItem {
    text: String,
    path: String,
    cjk: bool,
    holders: usize,
}

fn main() -> Result<(), IndexError> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dict = args.iter().any(|arg| arg == "--dict");
    let runs = args
        .iter()
        .position(|arg| arg == "--runs")
        .and_then(|at| args.get(at + 1)?.parse().ok())
        .unwrap_or(3);
    let segmenter: Arc<dyn CjkSegmenter> = if dict {
        Arc::new(DictCjkSegmenter::from_utf8(cjk_dictionary().as_bytes())?)
    } else {
        Arc::new(weavon_index::BigramSegmenter)
    };
    let config = IndexConfig::new(segmenter);
    let texts = synthetic_corpus(DOCUMENTS, SEED);
    let corpus_bytes: usize = texts.iter().map(|(_, text)| text.len()).sum();
    let queries = known_items(&texts, QUERIES, SEED);
    println!(
        "corpus: {DOCUMENTS} documents, {:.1} MiB, segmenter {}",
        corpus_bytes as f64 / (1 << 20) as f64,
        config.segmenter.id().label()
    );
    let results = (0..runs)
        .map(|_| run(&config, &texts, &queries))
        .collect::<Result<Vec<Run>, IndexError>>()?;
    report(&results, &queries);
    Ok(())
}

fn run(
    config: &IndexConfig,
    texts: &[(String, String)],
    queries: &[KnownItem],
) -> Result<Run, IndexError> {
    let none = Interrupt::none();
    let mut corpus = MemCorpus::from_texts(texts);
    let started = Instant::now();
    let mut builder = IndexBuilder::new(config.clone());
    builder.sync(&mut corpus, &none)?;
    let build = started.elapsed();
    let started = Instant::now();
    let bytes = builder.encode(&none)?;
    let encode = started.elapsed();
    drop(builder);
    let started = Instant::now();
    let index = CorpusIndex::open(&bytes, config, &none)?;
    let open = started.elapsed();
    let bodies: HashMap<&str, &str> = texts
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let mut times = Vec::with_capacity(queries.len());
    let (mut ranks, mut first_holds) = (Vec::new(), Vec::new());
    for item in queries {
        let started = Instant::now();
        let hits = index.search(&Query::new(&item.text), &none)?;
        times.push(started.elapsed());
        ranks.push(hits.iter().position(|hit| hit.path == item.path));
        first_holds.push(
            hits.first()
                .is_some_and(|hit| bodies[hit.path].contains(&item.text)),
        );
    }
    let entities = entity_lookups(&index);
    let update = update_ten(&index, &mut corpus)?;
    Ok(Run {
        build,
        encode,
        open,
        bytes: bytes.len(),
        terms: index.term_count(),
        queries: times,
        entities,
        update,
        ranks,
        first_holds,
    })
}

fn entity_lookups(index: &CorpusIndex) -> Vec<Duration> {
    let mut keys: Vec<(EntityKind, String)> = Vec::new();
    for kind in EntityKind::ALL {
        let all = index.query_entities(kind, "", KeyMatch::Prefix);
        keys.extend(
            all.iter()
                .step_by((all.len() / 100).max(1))
                .take(100)
                .map(|hit| (kind, hit.key.to_owned())),
        );
    }
    let mut times = Vec::with_capacity(1_000);
    for (kind, key) in keys.iter().cycle().take(500) {
        let started = Instant::now();
        let exact = index.query_entities(*kind, key, KeyMatch::Exact);
        times.push(started.elapsed());
        assert!(!exact.is_empty(), "{key}");
        let prefix = &key[..key.char_indices().nth(4).map_or(key.len(), |(at, _)| at)];
        let started = Instant::now();
        let hits = index.query_entities(*kind, prefix, KeyMatch::Prefix);
        times.push(started.elapsed());
        assert!(hits.len() >= exact.len());
    }
    times
}

fn update_ten(index: &CorpusIndex, corpus: &mut MemCorpus) -> Result<Duration, IndexError> {
    let paths: Vec<String> = corpus
        .files
        .keys()
        .step_by(DOCUMENTS / 10)
        .take(10)
        .cloned()
        .collect();
    for (n, path) in paths.iter().enumerate() {
        corpus.put(path, &format!("Edited {n}\nThe new text of edit {n}."), 2);
    }
    let started = Instant::now();
    let (_, stats) = index.update(corpus, &Interrupt::none())?;
    let elapsed = started.elapsed();
    assert_eq!((stats.updated, stats.added, stats.removed), (10, 0, 0));
    Ok(elapsed)
}

fn known_items(texts: &[(String, String)], count: usize, seed: u64) -> Vec<KnownItem> {
    let mut rng = SplitMix64::new(seed ^ 0x5eed);
    let mut items = Vec::with_capacity(count);
    while items.len() < count {
        let (path, text) = rng.pick(texts);
        let body: Vec<&str> = text
            .lines()
            .skip(1)
            .filter(|line| line.len() > 40)
            .collect();
        if body.is_empty() {
            continue;
        }
        let line = *rng.pick(&body);
        let cjk = path.starts_with("zh/") || path.starts_with("ja/");
        let query = if cjk {
            let words = if path.starts_with("zh/") {
                common::ZH_WORDS
            } else {
                common::JA_WORDS
            };
            cjk_run(&mut rng, line, words)
        } else {
            let words: Vec<&str> = line
                .split_whitespace()
                .filter(|word| !word.starts_with('#'))
                .collect();
            let take = (3 + rng.below(3)).min(words.len());
            let start = rng.below(words.len() - take + 1);
            Some(words[start..start + take].join(" "))
        };
        if let Some(text) = query {
            let holders = texts
                .iter()
                .filter(|(_, body)| body.contains(&text))
                .count();
            items.push(KnownItem {
                text,
                path: path.clone(),
                cjk,
                holders,
            });
        }
    }
    items
}

fn cjk_run(rng: &mut SplitMix64, line: &str, words: &[&str]) -> Option<String> {
    let sentence = line.split('。').find(|part| !part.is_empty())?;
    let mut parts = Vec::new();
    let mut rest = sentence;
    while !rest.is_empty() {
        let word = words.iter().find(|word| rest.starts_with(**word))?;
        parts.push(*word);
        rest = &rest[word.len()..];
    }
    let take = (2 + rng.below(2)).min(parts.len());
    let start = rng.below(parts.len() - take + 1);
    Some(parts[start..start + take].concat())
}

fn percentile(sorted: &[Duration], share: f64) -> Duration {
    sorted[((sorted.len() - 1) as f64 * share).round() as usize]
}

fn report(runs: &[Run], queries: &[KnownItem]) {
    let ms = |duration: Duration| duration.as_secs_f64() * 1e3;
    let us = |duration: Duration| duration.as_secs_f64() * 1e6;
    for (number, run) in runs.iter().enumerate() {
        let mut queries = run.queries.clone();
        queries.sort_unstable();
        let mut entities = run.entities.clone();
        entities.sort_unstable();
        println!(
            "run {}: build {:.0} ms, encode {:.0} ms, open {:.0} ms, file {:.1} MiB, {} terms",
            number + 1,
            ms(run.build),
            ms(run.encode),
            ms(run.open),
            run.bytes as f64 / (1 << 20) as f64,
            run.terms
        );
        println!(
            "  {} queries: p50 {:.0} us, p95 {:.0} us, p99 {:.0} us, max {:.0} us",
            queries.len(),
            us(percentile(&queries, 0.5)),
            us(percentile(&queries, 0.95)),
            us(percentile(&queries, 0.99)),
            us(percentile(&queries, 1.0))
        );
        println!(
            "  {} entity lookups: p50 {:.1} us, p99 {:.1} us, max {:.1} us",
            entities.len(),
            us(percentile(&entities, 0.5)),
            us(percentile(&entities, 0.99)),
            us(percentile(&entities, 1.0))
        );
        println!("  update of 10 edited documents: {:.0} ms", ms(run.update));
    }
    let Some(first) = runs.first() else {
        return;
    };
    assert!(
        runs.iter().all(|run| run.ranks == first.ranks),
        "the ranks differ between runs"
    );
    let groups = [
        Group {
            name: "all",
            member: |_| true,
        },
        Group {
            name: "Latin",
            member: |item| !item.cjk,
        },
        Group {
            name: "CJK",
            member: |item| item.cjk,
        },
        Group {
            name: "text in one document",
            member: |item| item.holders == 1,
        },
    ];
    for Group { name, member } in groups {
        let picked: Vec<usize> = (0..queries.len())
            .filter(|&at| member(&queries[at]))
            .collect();
        let count = picked.len().max(1) as f64;
        let found = picked
            .iter()
            .filter(|&&at| first.ranks[at].is_some())
            .count();
        let reciprocal: f64 = picked
            .iter()
            .filter_map(|&at| first.ranks[at])
            .map(|rank| 1.0 / (rank + 1) as f64)
            .sum();
        let holds = picked.iter().filter(|&&at| first.first_holds[at]).count();
        let holders: usize = picked.iter().map(|&at| queries[at].holders).sum();
        println!(
            "quality, {name}: {} queries, recall at 10 {:.3}, MRR {:.3}, first hit holds the text {:.3}, mean {:.1} documents hold the text",
            picked.len(),
            found as f64 / count,
            reciprocal / count,
            holds as f64 / count,
            holders as f64 / count
        );
    }
}
