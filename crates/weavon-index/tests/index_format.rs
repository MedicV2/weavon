//! An index file is deterministic, reads back as the same index, and a
//! damaged or hostile file gives a typed error and never a panic.

#![allow(clippy::unwrap_used, reason = "a failed step stops the test")]

mod common;

use std::sync::Arc;

use common::{SplitMix64, build_index, source_document, synthetic_corpus};
use weavon_core::CancelToken;
use weavon_core::shared::sha256;
use weavon_index::{
    BlockKind, BlockLocator, CorpusIndex, DictCjkSegmenter, EntityKind, FileStamp, IndexBuilder,
    IndexConfig, IndexError, IndexLimits, Interrupt, KeyMatch, Query, QueryMode, TextBlock,
};

const HEADER_LEN: usize = 32;
const TABLE_END: usize = HEADER_LEN + 7 * 24;

fn encode(config: &IndexConfig, texts: &[(String, String)]) -> Vec<u8> {
    let mut builder = IndexBuilder::new(config.clone());
    for (path, text) in texts {
        builder.insert(source_document(path, text)).unwrap();
    }
    builder.encode(&Interrupt::none()).unwrap()
}

fn open(bytes: &[u8]) -> Result<CorpusIndex, IndexError> {
    CorpusIndex::open(bytes, &IndexConfig::default(), &Interrupt::none())
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn reseal(file: &mut [u8]) {
    file[24..28].fill(0);
    let checksum = crc32(file);
    file[24..28].copy_from_slice(&checksum.to_le_bytes());
}

fn section_at(file: &[u8], index: usize) -> usize {
    let entry = HEADER_LEN + index * 24 + 8;
    u64::from_le_bytes(file[entry..entry + 8].try_into().unwrap()) as usize
}

fn small_corpus() -> Vec<(String, String)> {
    synthetic_corpus(24, 7)
}

fn tiny_corpus() -> Vec<(String, String)> {
    [
        ("a.txt", "Deal\n# Fees\n\nThe Customer (the \"Buyer\") shall pay $1,000 by March 3, 2024 under Section 2.\n\n北京大学合同"),
        ("b/c.txt", "Note\nThe agreement services and fees are in Exhibit A."),
    ]
    .map(|(path, text)| (path.to_owned(), text.to_owned()))
    .to_vec()
}

#[test]
fn the_same_documents_give_the_same_bytes_in_any_order() {
    let config = IndexConfig::default();
    let texts = small_corpus();
    let mut reversed = texts.clone();
    reversed.reverse();
    let bytes = encode(&config, &texts);
    assert_eq!(bytes, encode(&config, &reversed));
    let index = open(&bytes).unwrap();
    assert_eq!(
        index.to_builder().encode(&Interrupt::none()).unwrap(),
        bytes
    );
}

#[test]
fn an_index_reads_back_each_document_record() {
    let text = "Supply Agreement\n# Fees\n\nThe Customer shall pay $1,000 by March 3, 2024.";
    let mut document = source_document("deals/a.txt", text);
    document.stamp = FileStamp {
        mtime_secs: -5,
        mtime_nanos: 999_999_999,
        size: 77,
    };
    let mut builder = IndexBuilder::new(IndexConfig::default());
    builder.insert(document).unwrap();
    let index = open(&builder.encode(&Interrupt::none()).unwrap()).unwrap();
    assert_eq!(index.len(), 1);
    let info = index.document("deals/a.txt").unwrap();
    assert_eq!(info.path(), "deals/a.txt");
    assert_eq!(info.content_hash(), &sha256(text.as_bytes()));
    assert_eq!(
        info.stamp(),
        FileStamp {
            mtime_secs: -5,
            mtime_nanos: 999_999_999,
            size: 77
        }
    );
    assert_eq!(info.format(), "text");
    assert_eq!(info.title(), "Supply Agreement");
    assert_eq!(info.token_count(), 2 + 1 + 10);
    let blocks: Vec<_> = info.blocks().collect();
    assert_eq!(
        blocks,
        [
            (BlockKind::Heading, "b1", "Fees", Some(0..6)),
            (
                BlockKind::Body,
                "b2",
                "The Customer shall pay $1,000 by March 3, 2024.",
                Some(8..55)
            ),
        ]
    );
    assert!(index.document("deals/b.txt").is_none());
    let amounts = index.query_entities(EntityKind::Amount, "usd 1000", KeyMatch::Exact);
    assert_eq!(amounts.len(), 1);
    assert_eq!(amounts[0].locator, "b2");
    assert_eq!(&blocks[1].2[amounts[0].span.clone()], "$1,000");
}

#[test]
fn the_checksum_is_the_crc32_of_gzip_and_zip() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    let mut file = encode(&IndexConfig::default(), &tiny_corpus());
    let stored = u32::from_le_bytes(file[24..28].try_into().unwrap());
    file[24..28].fill(0);
    assert_eq!(stored, crc32(&file));
}

#[test]
fn a_wrong_magic_version_or_flag_is_refused() {
    let bytes = encode(&IndexConfig::default(), &small_corpus());
    assert!(matches!(open(b""), Err(IndexError::NotAnIndex)));
    assert!(matches!(
        open(b"%PDF-1.7 and more bytes"),
        Err(IndexError::NotAnIndex)
    ));
    let mut file = bytes.clone();
    file[0] = b'X';
    assert!(matches!(open(&file), Err(IndexError::NotAnIndex)));
    let mut file = bytes.clone();
    file[8] = 1;
    reseal(&mut file);
    let error = open(&file).err().unwrap();
    assert!(matches!(error, IndexError::UnsupportedVersion(1)));
    assert_eq!(
        error.to_string(),
        "The index has format version 1, and this build reads version 2."
    );
    let mut file = bytes.clone();
    file[10] = 1;
    reseal(&mut file);
    assert!(matches!(open(&file), Err(IndexError::UnsupportedFlags(1))));
    let mut file = bytes;
    file.push(0);
    assert!(matches!(open(&file), Err(IndexError::Corrupt { .. })));
}

#[test]
fn each_truncation_and_each_bit_flip_is_an_error() {
    let bytes = encode(&IndexConfig::default(), &tiny_corpus());
    for len in 0..bytes.len() {
        assert!(open(&bytes[..len]).is_err(), "truncated to {len}");
    }
    for at in 0..bytes.len() {
        let mut file = bytes.clone();
        file[at] ^= 1 << (at % 8);
        assert!(open(&file).is_err(), "flip at {at}");
    }
}

#[test]
fn a_huge_count_is_refused_before_allocation() {
    let bytes = encode(&IndexConfig::default(), &small_corpus());
    for section in 1..7 {
        let at = section_at(&bytes, section);
        let mut file = bytes.clone();
        file[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        reseal(&mut file);
        match open(&file) {
            Err(IndexError::Corrupt { .. } | IndexError::LimitExceeded { .. }) => {}
            other => panic!("section {section} gave {other:?}"),
        }
    }
}

#[test]
fn a_resealed_random_edit_gives_an_error_or_a_usable_index() {
    let bytes = encode(&IndexConfig::default(), &tiny_corpus());
    let mut rng = SplitMix64::new(99);
    let (mut refused, mut opened) = (0, 0);
    for _ in 0..2_000 {
        let mut file = bytes.clone();
        for _ in 0..1 + rng.below(4) {
            let at = TABLE_END + rng.below(file.len() - TABLE_END);
            file[at] = match rng.below(4) {
                0 => 0,
                1 => 0xFF,
                2 => file[at] ^ (1 << rng.below(8)),
                _ => rng.next_u64() as u8,
            };
        }
        reseal(&mut file);
        let Ok(index) = open(&file) else {
            refused += 1;
            continue;
        };
        opened += 1;
        for query in ["the agreement", "合同", "services fees"] {
            for mode in [QueryMode::All, QueryMode::Any] {
                let query = Query {
                    mode,
                    ..Query::new(query)
                };
                index.search(&query, &Interrupt::none()).unwrap();
            }
        }
        for kind in EntityKind::ALL {
            index.query_entities(kind, "", KeyMatch::Prefix);
        }
        index.to_builder().encode(&Interrupt::none()).unwrap();
    }
    assert!(
        refused > 0 && opened > 0,
        "{refused} refused, {opened} opened"
    );
}

#[test]
fn the_limits_bound_what_a_file_may_hold() {
    let bytes = encode(&IndexConfig::default(), &small_corpus());
    let limits = |limits: IndexLimits| IndexConfig {
        limits,
        ..IndexConfig::default()
    };
    let cases = [
        (
            "max_documents",
            IndexLimits {
                max_documents: 23,
                ..IndexLimits::default()
            },
        ),
        (
            "max_terms",
            IndexLimits {
                max_terms: 10,
                ..IndexLimits::default()
            },
        ),
        (
            "max_entities",
            IndexLimits {
                max_entities: 1,
                ..IndexLimits::default()
            },
        ),
        (
            "max_index_bytes",
            IndexLimits {
                max_index_bytes: 1_000,
                ..IndexLimits::default()
            },
        ),
    ];
    for (name, case) in cases {
        match CorpusIndex::open(&bytes, &limits(case), &Interrupt::none()) {
            Err(IndexError::LimitExceeded { limit, .. }) => assert_eq!(limit, name),
            other => panic!("{name} gave {other:?}"),
        }
    }
}

#[test]
fn a_file_opens_only_with_its_own_segmenter() {
    let bytes = encode(&IndexConfig::default(), &small_corpus());
    let dict = DictCjkSegmenter::from_utf8("合同 10\n".as_bytes()).unwrap();
    let config = IndexConfig::new(Arc::new(dict));
    match CorpusIndex::open(&bytes, &config, &Interrupt::none()) {
        Err(IndexError::SegmenterMismatch { index, given }) => {
            assert_eq!(index, "bigram");
            assert!(given.starts_with("dictionary of 1 words ("), "{given}");
        }
        other => panic!("{other:?}"),
    }
    let dict_bytes = encode(&config, &small_corpus());
    assert!(CorpusIndex::open(&dict_bytes, &config, &Interrupt::none()).is_ok());
    assert!(matches!(
        open(&dict_bytes),
        Err(IndexError::SegmenterMismatch { .. })
    ));
}

#[test]
fn a_cancelled_token_stops_a_build_and_an_open() {
    let config = IndexConfig::default();
    let bytes = encode(&config, &small_corpus());
    let token = CancelToken::new();
    token.cancel();
    let interrupt = Interrupt::none().with_cancel(token);
    assert!(matches!(
        CorpusIndex::open(&bytes, &config, &interrupt),
        Err(IndexError::Cancelled)
    ));
    let mut builder = IndexBuilder::new(config);
    builder
        .insert(source_document("a.txt", "T\nwords"))
        .unwrap();
    assert!(matches!(
        builder.build(&interrupt),
        Err(IndexError::Cancelled)
    ));
}

#[test]
fn an_empty_index_is_valid() {
    let index = build_index(&IndexConfig::default(), &[]);
    assert!(index.is_empty());
    assert_eq!(index.term_count(), 0);
    assert_eq!(index.documents().len(), 0);
}

fn with_limits(limits: IndexLimits) -> IndexConfig {
    IndexConfig {
        limits,
        ..IndexConfig::default()
    }
}

#[test]
fn open_checks_the_postings_and_text_limits() {
    let bytes = encode(
        &IndexConfig::default(),
        &[("a.txt".to_owned(), "A\nalpha".to_owned())],
    );
    let open_with =
        |limits: IndexLimits| CorpusIndex::open(&bytes, &with_limits(limits), &Interrupt::none());
    let postings = |max_postings| IndexLimits {
        max_postings,
        ..IndexLimits::default()
    };
    let text = |max_text_bytes| IndexLimits {
        max_text_bytes,
        ..IndexLimits::default()
    };
    for (limits, name, value, max) in [
        (postings(0), "max_postings", 2, 0),
        (postings(1), "max_postings", 2, 1),
        (text(0), "max_text_bytes", 1, 0),
        (text(5), "max_text_bytes", 6, 5),
    ] {
        match open_with(limits) {
            Err(IndexError::LimitExceeded {
                limit,
                value: found,
                max: limit_max,
            }) => assert_eq!((limit, found, limit_max), (name, value, max)),
            other => panic!("{name} {max} gave {other:?}"),
        }
    }
    assert_eq!(open_with(postings(2)).unwrap().len(), 1);
    assert_eq!(open_with(text(6)).unwrap().len(), 1);
}

#[test]
fn the_segmenter_is_checked_before_the_tables_are_read() {
    let bytes = encode(&IndexConfig::default(), &small_corpus());
    let dict = DictCjkSegmenter::from_utf8("合同 10\n".as_bytes()).unwrap();
    let config = IndexConfig {
        limits: IndexLimits {
            max_documents: 0,
            max_terms: 0,
            max_postings: 0,
            ..IndexLimits::default()
        },
        ..IndexConfig::new(Arc::new(dict))
    };
    assert!(matches!(
        CorpusIndex::open(&bytes, &config, &Interrupt::none()),
        Err(IndexError::SegmenterMismatch { .. })
    ));
}

#[test]
fn a_file_opens_only_with_its_own_token_limit() {
    let narrow = with_limits(IndexLimits {
        max_token_bytes: 4,
        ..IndexLimits::default()
    });
    let bytes = encode(&narrow, &tiny_corpus());
    match open(&bytes) {
        Err(IndexError::TokenLimitMismatch { index, given }) => assert_eq!((index, given), (4, 64)),
        other => panic!("{other:?}"),
    }
    let index = CorpusIndex::open(&bytes, &narrow, &Interrupt::none()).unwrap();
    assert!(matches!(
        index.update(&mut common::MemCorpus::default(), &Interrupt::none()),
        Ok((_, _))
    ));
}

#[test]
fn the_entity_limit_holds_while_documents_are_added() {
    let mut builder = IndexBuilder::new(with_limits(IndexLimits {
        max_entities: 3,
        ..IndexLimits::default()
    }));
    builder
        .insert(source_document("a.txt", "A\nPay $1 and $2."))
        .unwrap();
    match builder.insert(source_document("b.txt", "B\nPay $3 and $4.")) {
        Err(IndexError::LimitExceeded { limit, value, max }) => {
            assert_eq!((limit, value, max), ("max_entities", 4, 3))
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(builder.len(), 1);
    builder
        .insert(source_document("a.txt", "A\nPay $1."))
        .unwrap();
    builder
        .insert(source_document("b.txt", "B\nPay $3 and $4."))
        .unwrap();
    assert!(builder.remove(&weavon_index::DocPath::new("a.txt").unwrap()));
    builder
        .insert(source_document("c.txt", "C\nPay $5."))
        .unwrap();
    let index = builder.build(&Interrupt::none()).unwrap();
    assert_eq!(
        index
            .query_entities(EntityKind::Amount, "usd ", KeyMatch::Prefix)
            .len(),
        3
    );
}

#[test]
fn a_block_span_that_ends_before_it_starts_is_refused() {
    let mut document = source_document("a.txt", "A\nalpha");
    document.text.blocks.push(TextBlock {
        kind: BlockKind::Body,
        locator: BlockLocator::new("b9").unwrap(),
        text: "beta".to_owned(),
        source_span: Some(std::ops::Range { start: 2, end: 1 }),
    });
    let mut builder = IndexBuilder::new(IndexConfig::default());
    match builder.insert(document) {
        Err(IndexError::InvalidSourceSpan { start, end }) => assert_eq!((start, end), (2, 1)),
        other => panic!("{other:?}"),
    }
    assert!(builder.is_empty());
    let mut empty = source_document("b.txt", "B\nbeta");
    empty.text.blocks[0].source_span = Some(7..7);
    builder.insert(empty).unwrap();
    assert!(builder.build(&Interrupt::none()).is_ok());
}
