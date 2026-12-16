//! The entity table of an index of contract fixtures holds each expected
//! entity and no other. The precision and the recall of each kind are 1.
//!
//! The fixtures in `tests/fixtures/` are a mutual non-disclosure agreement
//! in UK style, a master services agreement in US style, a facility
//! agreement with three parties, and notes with near misses of each kind.

#![allow(clippy::unwrap_used, reason = "a failed step stops the test")]

mod common;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use common::{SplitMix64, build_index};
use weavon_index::{CorpusIndex, EntityKind, IndexConfig, KeyMatch, extract_entities};

use EntityKind::{Amount, CrossReference as Ref, Date, DefinedTerm as Term, Party};

const FIXTURES: [(&str, &str); 4] = [
    ("nda.txt", include_str!("fixtures/nda.txt")),
    ("msa.txt", include_str!("fixtures/msa.txt")),
    ("facility.txt", include_str!("fixtures/facility.txt")),
    ("negatives.txt", include_str!("fixtures/negatives.txt")),
];

const EXPECTED: &[(&str, EntityKind, &str, &str)] = &[
    ("nda.txt", Term, "agreement", "Agreement"),
    ("nda.txt", Date, "2023-04-01", "1st day of April, 2023"),
    (
        "nda.txt",
        Party,
        "harlow robotics limited",
        "Harlow Robotics Limited",
    ),
    ("nda.txt", Term, "harlow", "Harlow"),
    ("nda.txt", Party, "kestrel media gmbh", "Kestrel Media GmbH"),
    ("nda.txt", Term, "kestrel", "Kestrel"),
    ("nda.txt", Term, "party", "Party"),
    ("nda.txt", Term, "parties", "Parties"),
    (
        "nda.txt",
        Term,
        "confidential information",
        "Confidential Information",
    ),
    ("nda.txt", Date, "2023-04-01", "1 April 2023"),
    ("nda.txt", Term, "purpose", "Purpose"),
    ("nda.txt", Ref, "schedule 1", "Schedule 1"),
    ("nda.txt", Ref, "clause 4", "Clause 4"),
    ("nda.txt", Ref, "clause 2", "Clause 2"),
    ("nda.txt", Amount, "gbp 25000", "£25,000"),
    ("nda.txt", Ref, "clause 5", "Clauses 5"),
    ("nda.txt", Ref, "clause 6", "6"),
    ("nda.txt", Date, "2026-03-31", "31 March 2026"),
    ("nda.txt", Ref, "clause 7.2(b)", "Clause 7.2(b)"),
    ("msa.txt", Term, "agreement", "Agreement"),
    ("msa.txt", Date, "2024-01-15", "January 15, 2024"),
    ("msa.txt", Term, "effective date", "Effective Date"),
    (
        "msa.txt",
        Party,
        "meridian health inc.",
        "Meridian Health Inc.",
    ),
    ("msa.txt", Term, "client", "Client"),
    ("msa.txt", Party, "northgate labs llc", "Northgate Labs LLC"),
    ("msa.txt", Term, "provider", "Provider"),
    ("msa.txt", Ref, "article 1", "Article I"),
    ("msa.txt", Term, "services", "Services"),
    ("msa.txt", Ref, "exhibit a", "Exhibit A"),
    ("msa.txt", Ref, "section 2.3(a)", "Section 2.3(a)"),
    ("msa.txt", Ref, "article 2", "Article II"),
    ("msa.txt", Amount, "usd 1250000", "$1,250,000.00"),
    ("msa.txt", Amount, "usd 4500000", "USD 4.5 million"),
    ("msa.txt", Amount, "usd 75000", "75,000 USD"),
    ("msa.txt", Ref, "schedule b", "Schedule B"),
    ("msa.txt", Ref, "article 3", "Article III"),
    ("msa.txt", Date, "2026-12-31", "Dec. 31, 2026"),
    ("msa.txt", Ref, "article 5", "Article V"),
    ("msa.txt", Ref, "section 8.1", "Sections 8.1"),
    ("msa.txt", Ref, "section 8.2", "8.2"),
    ("msa.txt", Date, "2025-06-30", "2025-06-30"),
    ("msa.txt", Ref, "article 3", "Article III"),
    ("facility.txt", Date, "2024-09-03", "3 September 2024"),
    (
        "facility.txt",
        Party,
        "larkspur energy plc",
        "Larkspur Energy plc",
    ),
    ("facility.txt", Term, "borrower", "Borrower"),
    ("facility.txt", Party, "upland bank ag", "Upland Bank AG"),
    ("facility.txt", Term, "agent", "Agent"),
    (
        "facility.txt",
        Party,
        "vantage capital s.a.",
        "Vantage Capital S.A.",
    ),
    ("facility.txt", Term, "lender", "Lender"),
    ("facility.txt", Amount, "eur 250000000", "EUR 250 million"),
    ("facility.txt", Term, "facility", "Facility"),
    (
        "facility.txt",
        Term,
        "availability period",
        "Availability Period",
    ),
    ("facility.txt", Date, "2025-09-30", "Sept. 30, 2025"),
    ("facility.txt", Term, "margin", "Margin"),
    ("facility.txt", Ref, "annex b-1", "Annex B-1"),
    ("facility.txt", Amount, "eur 150000", "€150,000"),
    ("facility.txt", Ref, "section 2.1", "Sections 2.1"),
    ("facility.txt", Ref, "section 2.2", "2.2"),
    ("facility.txt", Ref, "section 2.3", "2.3"),
    ("facility.txt", Amount, "eur 1000000", "EUR 1,000,000"),
    ("facility.txt", Ref, "appendix c", "Appendix C"),
    ("facility.txt", Ref, "clause 14", "Clause 14"),
    ("facility.txt", Ref, "schedule 3", "Schedule 3"),
    ("facility.txt", Date, "2024-09-03", "2024-09-03"),
    ("facility.txt", Date, "2024-10-15", "15th October 2024"),
    ("facility.txt", Term, "dispute", "Dispute"),
];

type Row = (String, EntityKind, String, String);

fn index() -> CorpusIndex {
    build_index(&IndexConfig::default(), &FIXTURES)
}

fn found(index: &CorpusIndex) -> Vec<Row> {
    let mut rows = Vec::new();
    for kind in EntityKind::ALL {
        for hit in index.query_entities(kind, "", KeyMatch::Prefix) {
            let block = index
                .document(hit.path)
                .unwrap()
                .blocks()
                .find(|block| block.1 == hit.locator)
                .unwrap();
            assert_eq!(&block.2[hit.span.clone()], hit.raw);
            rows.push((
                hit.path.to_owned(),
                hit.kind,
                hit.key.to_owned(),
                hit.raw.to_owned(),
            ));
        }
    }
    rows
}

fn counts(rows: &[Row]) -> BTreeMap<&Row, usize> {
    let mut counts = BTreeMap::new();
    for row in rows {
        *counts.entry(row).or_insert(0) += 1;
    }
    counts
}

#[test]
fn each_kind_has_a_precision_and_a_recall_of_one() {
    let index = index();
    let found = found(&index);
    let expected: Vec<Row> = EXPECTED
        .iter()
        .map(|&(path, kind, key, raw)| (path.to_owned(), kind, key.to_owned(), raw.to_owned()))
        .collect();
    let (found_counts, expected_counts) = (counts(&found), counts(&expected));
    for kind in EntityKind::ALL {
        let of_kind = |counts: &BTreeMap<&Row, usize>| -> usize {
            counts
                .iter()
                .filter(|(row, _)| row.1 == kind)
                .map(|(_, n)| n)
                .sum()
        };
        let true_hits: usize = found_counts
            .iter()
            .filter(|(row, _)| row.1 == kind)
            .map(|(row, &n)| n.min(expected_counts.get(row).copied().unwrap_or(0)))
            .sum();
        let (retrieved, relevant) = (of_kind(&found_counts), of_kind(&expected_counts));
        assert!(relevant > 0, "{kind:?} has no case");
        assert_eq!(
            (true_hits, retrieved, relevant),
            (relevant, relevant, relevant),
            "{kind:?}"
        );
    }
    assert_eq!(found_counts, expected_counts);
}

#[test]
fn the_near_misses_give_no_entity() {
    let index = build_index(&IndexConfig::default(), &FIXTURES[3..]);
    assert_eq!(found(&index), []);
}

#[test]
fn a_key_matches_exactly_or_as_a_prefix() {
    let index = index();
    let exact = index.query_entities(Date, "2024-09-03", KeyMatch::Exact);
    let raws: Vec<&str> = exact.iter().map(|hit| hit.raw).collect();
    assert_eq!(raws, ["3 September 2024", "2024-09-03"]);
    assert!(exact.iter().all(|hit| hit.path == "facility.txt"));
    let in_2024: Vec<&str> = index
        .query_entities(Date, "2024-", KeyMatch::Prefix)
        .iter()
        .map(|hit| hit.key)
        .collect();
    assert_eq!(
        in_2024,
        ["2024-01-15", "2024-09-03", "2024-09-03", "2024-10-15"]
    );
    let articles = index.query_entities(Ref, "ARTICLE 3", KeyMatch::Exact);
    assert_eq!(articles.len(), 2);
    assert_eq!(articles[0].locator, "b7");
    assert_eq!(articles[1].locator, "b8");
    let terms = index.query_entities(Term, "Confidential  Information", KeyMatch::Exact);
    assert_eq!(terms.len(), 1);
    assert_eq!(terms[0].path, "nda.txt");
    assert!(
        index
            .query_entities(Party, "nobody", KeyMatch::Prefix)
            .is_empty()
    );
    assert_eq!(
        index.query_entities(Amount, "eur ", KeyMatch::Prefix).len(),
        3
    );
}

fn keys(text: &str) -> Vec<(EntityKind, String)> {
    extract_entities(text)
        .into_iter()
        .map(|entity| (entity.kind, entity.key))
        .collect()
}

fn has(text: &str, kind: EntityKind, key: &str) -> bool {
    keys(text).contains(&(kind, key.to_owned()))
}

#[test]
fn multibyte_text_at_each_window_edge_does_not_panic() {
    for wide in ["é", "€", "𝄞"] {
        let run = wide.repeat(200);
        for shift in 0..4 {
            let pad = "y".repeat(shift);
            let lookback = format!("{run}{pad} hereinafter \"Term\" applies.");
            assert!(has(&lookback, Term, "term"), "{wide} {shift}");
            let lookahead = format!("(\"Buyer\"){} {run}", " ".repeat(shift));
            assert!(has(&lookahead, Term, "buyer"), "{wide} {shift}");
        }
    }
}

#[test]
fn random_text_never_panics_and_each_raw_text_is_its_span() {
    const PIECES: [&str; 30] = [
        "(",
        ")",
        "\"",
        "\u{201C}",
        "\u{201D}",
        "hereinafter ",
        " ",
        "é",
        "€",
        "𝄞",
        "between ",
        "Acme ",
        "$",
        "-",
        ".",
        ",",
        "1",
        "USD",
        "January",
        "§",
        "Section ",
        "\u{A0}",
        "\n",
        " means ",
        "2024-01-02",
        "(the \"X\")",
        "17",
        ";",
        "€-.5",
        "Schedule ",
    ];
    let mut rng = SplitMix64::new(404);
    for _ in 0..4_000 {
        let text: String = (0..rng.below(160)).map(|_| *rng.pick(&PIECES)).collect();
        for entity in extract_entities(&text) {
            assert_eq!(
                text.get(entity.span.clone()),
                Some(entity.raw.as_str()),
                "{text:?}"
            );
        }
    }
}

#[test]
fn amounts_keep_their_sign_and_a_leading_decimal_point() {
    let cases = [
        ("-100 USD", "usd -100", "-100 USD"),
        (".50 USD", "usd 0.5", ".50 USD"),
        ("-.50 USD", "usd -0.5", "-.50 USD"),
        ("-$100", "usd -100", "-$100"),
        ("$-100", "usd -100", "$-100"),
        ("$.50", "usd 0.5", "$.50"),
        ("USD -1,250.75", "usd -1250.75", "USD -1,250.75"),
        ("a loss of -€2.5 million", "eur -2500000", "-€2.5 million"),
        ("-0 USD", "usd 0", "-0 USD"),
        ("pages 10-100 USD", "usd 100", "100 USD"),
        ("item-$5", "usd 5", "$5"),
    ];
    for (text, key, raw) in cases {
        let found: Vec<(String, String)> = extract_entities(text)
            .into_iter()
            .filter(|entity| entity.kind == Amount)
            .map(|entity| (entity.key, entity.raw))
            .collect();
        assert_eq!(found, [(key.to_owned(), raw.to_owned())], "{text}");
    }
}

#[test]
fn dates_accept_any_horizontal_space_and_verbs_are_not_references() {
    let date = |key: &str| vec![(Date, key.to_owned())];
    assert_eq!(
        keys("Signed on 17\u{A0}January\u{A0}2026."),
        date("2026-01-17")
    );
    assert_eq!(
        keys("Signed on January\u{202F}17,\u{2009}2026."),
        date("2026-01-17")
    );
    let verbs = "We can schedule 3 meetings, exhibit 2 charts and annex 4 towns.";
    assert!(keys(verbs).is_empty(), "{:?}", keys(verbs));
    let refs = |wanted: &[&str]| -> Vec<(EntityKind, String)> {
        wanted.iter().map(|key| (Ref, (*key).to_owned())).collect()
    };
    assert_eq!(
        keys("See Schedule 3, clause 12.2, § 4.2 and §5(a)."),
        refs(&["schedule 3", "clause 12.2", "section 4.2", "section 5(a)"])
    );
    assert_eq!(
        keys("Under §§ 4.2 and 4.3 and Schedules B and C."),
        refs(&["section 4.2", "section 4.3", "schedule b", "schedule c"])
    );
}

fn extraction_time(repeated: &str) -> (usize, Duration) {
    let start = Instant::now();
    let found = extract_entities(repeated).len();
    (found, start.elapsed())
}

#[test]
fn extraction_time_grows_linearly_with_repeated_patterns() {
    type Shape = (&'static str, fn(usize) -> String, usize);
    let shapes: [Shape; 4] = [
        ("unclosed quotes", |n| "\u{201C}a ".repeat(n), 0),
        ("quoted parentheticals", |n| "(\"A\") ".repeat(n), 1),
        ("party lists", |n| "between Acme (\"A\") ".repeat(n), 2),
        ("amounts", |n| "$1 ".repeat(n), 1),
    ];
    for (name, make, per_repeat) in shapes {
        let (small_found, small_time) = extraction_time(&make(6_000));
        let (large_found, large_time) = extraction_time(&make(24_000));
        assert_eq!(
            (small_found, large_found),
            (6_000 * per_repeat, 24_000 * per_repeat),
            "{name}"
        );
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(
                large_time <= small_time * 8 + Duration::from_millis(20),
                "{name}: {small_time:?} for 6,000 repeats, {large_time:?} for 24,000"
            );
        }
    }
}
