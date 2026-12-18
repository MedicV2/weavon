//! Search ranks documents by BM25F with AND and OR terms, field weights,
//! the phrase boost and the path order, and names the best block of each hit.

#![allow(clippy::unwrap_used, reason = "a failed step stops the test")]

mod common;

use common::build_index;
use weavon_core::CancelToken;
use weavon_index::{
    BlockKind, Bm25Params, CorpusIndex, IndexConfig, IndexError, IndexLimits, Interrupt, Query,
    QueryMode, SearchHit,
};

fn paths<'a>(hits: &[SearchHit<'a>]) -> Vec<&'a str> {
    hits.iter().map(|hit| hit.path).collect()
}

fn search<'a>(index: &'a CorpusIndex, text: &str) -> Vec<SearchHit<'a>> {
    index.search(&Query::new(text), &Interrupt::none()).unwrap()
}

#[test]
fn all_needs_each_term_and_any_needs_one() {
    let index = build_index(
        &IndexConfig::default(),
        &[
            ("a.txt", "Title A\nalpha beta"),
            ("b.txt", "Title B\nalpha delta"),
            ("c.txt", "Title C\nbeta gamma"),
            ("d.txt", "Title D\nepsilon"),
        ],
    );
    assert_eq!(paths(&search(&index, "alpha beta")), ["a.txt"]);
    let any = Query {
        mode: QueryMode::Any,
        ..Query::new("alpha beta")
    };
    let hits = index.search(&any, &Interrupt::none()).unwrap();
    assert_eq!(paths(&hits)[0], "a.txt");
    let mut rest = paths(&hits)[1..].to_vec();
    rest.sort_unstable();
    assert_eq!(rest, ["b.txt", "c.txt"]);
    assert!(search(&index, "alpha zeta").is_empty());
}

#[test]
fn equal_scores_rank_by_path() {
    let text = "Same\nthe same words in each file";
    let index = build_index(
        &IndexConfig::default(),
        &[
            ("m/b.txt", text),
            ("c.txt", text),
            ("m/a.txt", text),
            ("a.txt", text),
        ],
    );
    let hits = search(&index, "words");
    assert_eq!(paths(&hits), ["a.txt", "c.txt", "m/a.txt", "m/b.txt"]);
    assert!(hits.windows(2).all(|pair| pair[0].score == pair[1].score));
}

#[test]
fn title_and_heading_matches_outrank_body_matches() {
    let index = build_index(
        &IndexConfig::default(),
        &[
            ("body.txt", "Other report\nzebra crossing rules apply"),
            (
                "heading.txt",
                "Other report\n# zebra crossing\n\nrules apply",
            ),
            ("title.txt", "Zebra report\nother crossing rules apply"),
        ],
    );
    assert_eq!(
        paths(&search(&index, "zebra")),
        ["title.txt", "heading.txt", "body.txt"]
    );
}

#[test]
fn a_document_with_the_phrase_ranks_first() {
    let index = build_index(
        &IndexConfig::default(),
        &[
            ("a.txt", "Fruit\ngreen apple and red pear"),
            ("b.txt", "Fruit\nred apple and green pear"),
        ],
    );
    let hits = search(&index, "red apple");
    assert_eq!(paths(&hits), ["b.txt", "a.txt"]);
    assert!(hits[0].phrase && !hits[1].phrase);
    assert!(hits[0].score > hits[1].score);
    let hits = search(&index, "red-apple!");
    assert_eq!(paths(&hits), ["b.txt", "a.txt"]);
    assert!(hits[0].phrase);
}

#[test]
fn a_phrase_match_after_many_equal_scores_still_ranks_first() {
    let mut texts: Vec<(String, String)> = (0..40)
        .map(|n| {
            (
                format!("a{n:02}.txt"),
                "Fruit\nred pear and green apple".to_owned(),
            )
        })
        .collect();
    texts.push((
        "z.txt".to_owned(),
        "Fruit\nthe red apple is here".to_owned(),
    ));
    let pairs: Vec<(&str, &str)> = texts
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let index = build_index(&IndexConfig::default(), &pairs);
    for limit in [1, 10, 100] {
        let query = Query {
            limit,
            ..Query::new("red apple")
        };
        let hits = index.search(&query, &Interrupt::none()).unwrap();
        assert_eq!(hits[0].path, "z.txt", "limit {limit}");
        assert!(hits[0].phrase);
        assert_eq!(hits.len(), limit.min(41));
    }
}

#[test]
fn a_phrase_must_start_and_end_at_word_edges() {
    let index = build_index(
        &IndexConfig::default(),
        &[
            ("a.txt", "Fruit\nred apples grow here and red apple"),
            ("b.txt", "Fruit\nred applesauce and the apple of red"),
        ],
    );
    let hits = search(&index, "red apple");
    assert_eq!(paths(&hits)[0], "a.txt");
    assert!(hits[0].phrase);
    assert!(!hits[1].phrase);
}

#[test]
fn a_hit_names_its_best_block_with_a_snippet() {
    let index = build_index(
        &IndexConfig::default(),
        &[(
            "contract.txt",
            "Contract\n# Scope\n\nThe services are listed below.\n\n# Fees\n\nThe Fee is due in 30 days. The fee covers support.",
        )],
    );
    let hits = search(&index, "fee support");
    let hit = &hits[0];
    assert_eq!(hit.locator, Some("b4"));
    let span = hit.source_span.clone().unwrap();
    let source = "# Scope\n\nThe services are listed below.\n\n# Fees\n\nThe Fee is due in 30 days. The fee covers support.";
    assert_eq!(
        &source[span.start as usize..span.end as usize],
        "The Fee is due in 30 days. The fee covers support."
    );
    assert_eq!(
        hit.snippet,
        "The Fee is due in 30 days. The fee covers support."
    );
    let marked: Vec<&str> = hit
        .highlights
        .iter()
        .map(|range| &hit.snippet[range.clone()])
        .collect();
    assert_eq!(marked, ["Fee", "fee", "support"]);
}

#[test]
fn a_title_only_hit_has_no_locator() {
    let index = build_index(
        &IndexConfig::default(),
        &[("a.txt", "Quarterly Revenue\nnothing else")],
    );
    let hits = search(&index, "revenue");
    assert_eq!(hits[0].locator, None);
    assert_eq!(hits[0].snippet, "Quarterly Revenue");
    assert_eq!(hits[0].highlights.len(), 1);
    assert_eq!(hits[0].highlights[0], 10..17);
}

#[test]
fn a_long_block_gives_a_short_snippet_around_the_first_match() {
    let filler = "word ".repeat(300);
    let text = format!("Long\n{filler}needle {filler}");
    let index = build_index(&IndexConfig::default(), &[("a.txt", &text)]);
    let hit = &search(&index, "needle")[0];
    assert_eq!(hit.snippet.chars().count(), 196);
    assert!(hit.snippet.starts_with("word word"), "{}", hit.snippet);
    assert!(hit.snippet.ends_with("word word"), "{}", hit.snippet);
    assert_eq!(hit.highlights.len(), 1);
    assert_eq!(&hit.snippet[hit.highlights[0].clone()], "needle");
    assert_eq!(hit.highlights[0].start, 60);
}

#[test]
fn a_snippet_starts_and_ends_with_a_whole_word() {
    let before = "abcdefg ".repeat(40);
    let after = "hijklmn ".repeat(40);
    let text = format!("Long\n{before}needle {after}");
    let index = build_index(&IndexConfig::default(), &[("a.txt", &text)]);
    let hit = &search(&index, "needle")[0];
    assert_eq!(
        hit.snippet,
        format!(
            "{}needle {}hijklmn",
            "abcdefg ".repeat(7),
            "hijklmn ".repeat(15)
        )
    );
    assert_eq!(&hit.snippet[hit.highlights[0].clone()], "needle");
}

#[test]
fn a_word_that_the_snippet_would_cut_is_left_out() {
    let text = format!("Long\n{} needle {}", "y".repeat(400), "x".repeat(400));
    let index = build_index(&IndexConfig::default(), &[("a.txt", &text)]);
    let hit = &search(&index, "needle")[0];
    assert_eq!(hit.snippet, "needle");
    assert_eq!(&hit.snippet[hit.highlights[0].clone()], "needle");
}

#[test]
fn queries_and_documents_fold_case_width_and_compatibility_forms() {
    let index = build_index(
        &IndexConfig::default(),
        &[(
            "a.txt",
            "Notes\nＦＵＬＬ width text on the Straße, with ﬁnance and ＣＡＦÉ",
        )],
    );
    for query in [
        "full",
        "STRASSE",
        "strasse",
        "finance",
        "café",
        "CAFE\u{301}",
    ] {
        assert_eq!(paths(&search(&index, query)), ["a.txt"], "{query}");
    }
    let hit = &search(&index, "finance")[0];
    assert_eq!(&hit.snippet[hit.highlights[0].clone()], "ﬁnance");
}

#[test]
fn chinese_and_japanese_text_is_searchable_without_a_word_list() {
    let index = build_index(
        &IndexConfig::default(),
        &[
            ("zh.txt", "合同\n甲方应当在北京大学签署本协议。"),
            ("ja.txt", "契約\n東京大学で知的財産権の契約を結ぶ。"),
            ("mixed.txt", "Mixed\nThe 北京 office and the Tokyo office"),
        ],
    );
    assert_eq!(paths(&search(&index, "北京大学")), ["zh.txt"]);
    assert_eq!(paths(&search(&index, "知的財産権")), ["ja.txt"]);
    assert_eq!(paths(&search(&index, "北京 office")), ["mixed.txt"]);
    let hit = &search(&index, "签署")[0];
    assert_eq!(&hit.snippet[hit.highlights[0].clone()], "签署");
}

#[test]
fn limits_bound_the_query_and_the_results() {
    let texts: Vec<(String, String)> = (0..5)
        .map(|n| (format!("{n}.txt"), "T\nshared words".to_owned()))
        .collect();
    let pairs: Vec<(&str, &str)> = texts
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let config = IndexConfig {
        limits: IndexLimits {
            max_query_terms: 3,
            max_results: 2,
            ..IndexLimits::default()
        },
        ..IndexConfig::default()
    };
    let index = build_index(&config, &pairs);
    assert_eq!(search(&index, "shared").len(), 2);
    let one = Query {
        limit: 1,
        ..Query::new("shared")
    };
    assert_eq!(index.search(&one, &Interrupt::none()).unwrap().len(), 1);
    assert!(matches!(
        index.search(&Query::new("a b c d"), &Interrupt::none()),
        Err(IndexError::LimitExceeded {
            limit: "max_query_terms",
            value: 4,
            max: 3
        })
    ));
    assert_eq!(search(&index, "shared shared shared shared words").len(), 2);
}

#[test]
fn empty_queries_give_no_hits() {
    let index = build_index(&IndexConfig::default(), &[("a.txt", "T\nwords")]);
    for query in ["", "   ", "!!! ...", "unknown"] {
        assert!(search(&index, query).is_empty(), "{query}");
    }
    let empty = build_index(&IndexConfig::default(), &[]);
    assert!(search(&empty, "words").is_empty());
}

#[test]
fn a_cancelled_token_stops_a_search() {
    let index = build_index(&IndexConfig::default(), &[("a.txt", "T\nwords")]);
    let token = CancelToken::new();
    token.cancel();
    let interrupt = Interrupt::none().with_cancel(token);
    assert!(matches!(
        index.search(&Query::new("words"), &interrupt),
        Err(IndexError::Cancelled)
    ));
}

#[test]
fn a_phrase_after_a_rejected_partial_match_still_counts() {
    let index = build_index(
        &IndexConfig::default(),
        &[("a.txt", "T\né ba a a"), ("b.txt", "T\nba a a")],
    );
    let hits = search(&index, "a a");
    assert_eq!(paths(&hits), ["b.txt", "a.txt"]);
    assert!(hits.iter().all(|hit| hit.phrase), "{hits:?}");
}

#[test]
fn ranking_parameters_out_of_range_are_refused() {
    let index = build_index(
        &IndexConfig::default(),
        &[("a.txt", "T\nred apple"), ("b.txt", "T\napple red")],
    );
    let defaults = Bm25Params::default();
    let cases = [
        (
            "k1",
            Bm25Params {
                k1: -0.1,
                ..defaults
            },
        ),
        (
            "k1",
            Bm25Params {
                k1: f32::NAN,
                ..defaults
            },
        ),
        ("b", Bm25Params { b: 1.5, ..defaults }),
        (
            "b",
            Bm25Params {
                b: -0.5,
                ..defaults
            },
        ),
        (
            "title_weight",
            Bm25Params {
                title_weight: f32::INFINITY,
                ..defaults
            },
        ),
        (
            "heading_weight",
            Bm25Params {
                heading_weight: -1.0,
                ..defaults
            },
        ),
        (
            "body_weight",
            Bm25Params {
                body_weight: -0.1,
                ..defaults
            },
        ),
        (
            "phrase_boost",
            Bm25Params {
                phrase_boost: -0.5,
                ..defaults
            },
        ),
        (
            "phrase_boost",
            Bm25Params {
                phrase_boost: f32::NAN,
                ..defaults
            },
        ),
    ];
    for (name, params) in cases {
        let query = Query {
            limit: 1,
            params,
            ..Query::new("apple red")
        };
        match index.search(&query, &Interrupt::none()) {
            Err(IndexError::InvalidParameter { name: found, .. }) => assert_eq!(found, name),
            other => panic!("{name} gave {other:?}"),
        }
    }
}

#[test]
fn zero_weights_and_zero_saturation_give_finite_scores() {
    let index = build_index(
        &IndexConfig::default(),
        &[("a.txt", "apple\nother words"), ("b.txt", "T\napple")],
    );
    let query = Query {
        mode: QueryMode::Any,
        params: Bm25Params {
            k1: 0.0,
            title_weight: 0.0,
            ..Bm25Params::default()
        },
        ..Query::new("apple")
    };
    let hits = index.search(&query, &Interrupt::none()).unwrap();
    assert_eq!(paths(&hits), ["b.txt", "a.txt"]);
    assert!(hits[0].score > 0.0 && hits[1].score == 0.0, "{hits:?}");
}

#[test]
fn a_kind_matches_and_shows_only_blocks_of_that_field() {
    let index = build_index(
        &IndexConfig::default(),
        &[
            (
                "body.txt",
                "Notes\n# Summary\n\nThe payment terms are net 30.",
            ),
            ("head.txt", "Notes\n# Payment terms\n\nSee the schedule."),
            (
                "split.txt",
                "Notes\n# Payment\n\nThe terms are in the schedule.",
            ),
            ("title.txt", "Payment terms\nNothing here."),
        ],
    );
    let by_kind = |kind| {
        let query = Query {
            kind: Some(kind),
            ..Query::new("payment terms")
        };
        index.search(&query, &Interrupt::none()).unwrap()
    };
    let headings = by_kind(BlockKind::Heading);
    assert_eq!(paths(&headings), ["head.txt"]);
    assert_eq!(headings[0].locator, Some("b1"));
    assert_eq!(headings[0].kind, BlockKind::Heading);
    assert!(headings[0].phrase);
    let bodies = by_kind(BlockKind::Body);
    assert_eq!(paths(&bodies), ["body.txt"]);
    assert_eq!(bodies[0].locator, Some("b2"));
    assert_eq!(bodies[0].kind, BlockKind::Body);
    let titles = by_kind(BlockKind::Title);
    assert_eq!(paths(&titles), ["title.txt"]);
    assert_eq!(
        (titles[0].locator, titles[0].kind),
        (None, BlockKind::Title)
    );
    let mut all = paths(&search(&index, "payment terms"));
    all.sort_unstable();
    assert_eq!(all, ["body.txt", "head.txt", "split.txt", "title.txt"]);
}
