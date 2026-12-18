//! `read_within` never gives more tokens than its budget, keeps headings,
//! first sentences and table frames before whole paragraphs, and gives a
//! locator for each part that it leaves out.

#![allow(clippy::unwrap_used, reason = "a failed step stops the test")]

mod common;

use common::{build_index, extract_text};
use weavon_index::{
    BlockKind, ByteCounter, DocumentText, IndexConfig, Interrupt, OmissionKind, TokenCounter,
    read_within,
};

const FIXTURES: [(&str, &str); 3] = [
    ("msa.txt", include_str!("fixtures/msa.txt")),
    ("facility.txt", include_str!("fixtures/facility.txt")),
    ("nda.txt", include_str!("fixtures/nda.txt")),
];

const TABLE: &str = "Invoice 2026-114\n# Line items\n\n\
| Item | Qty | Amount |\n|---|---|---|\n\
| Row 1 | 1 | 10.00 |\n| Row 2 | 2 | 20.00 |\n| Row 3 | 3 | 30.00 |\n| Row 4 | 4 | 40.00 |\n\
| Row 5 | 5 | 50.00 |\n| Row 6 | 6 | 60.00 |\n| Row 7 | 7 | 70.00 |\n| Row 8 | 8 | 80.00 |\n\
| Row 9 | 9 | 90.00 |\n| Row 10 | 10 | 100.00 |\n| Row 11 | 11 | 110.00 |\n| Row 12 | 12 | 120.00 |\n\n\
Payment is due in 30 days. Late payments bear interest at 1.5% per month.";

fn words(text: &str) -> usize {
    text.split_whitespace().count()
}

fn thirds(text: &str) -> usize {
    text.len().div_ceil(3)
}

fn read(name: &str, text: &DocumentText, budget: usize, counter: &dyn TokenCounter) -> String {
    read_within(name, text, budget, counter, &Interrupt::none())
        .unwrap()
        .text
}

#[test]
fn a_document_that_fits_comes_back_whole() {
    for (name, source) in FIXTURES {
        let text = extract_text(source);
        let path = name;
        let whole = read_within(path, &text, usize::MAX, &ByteCounter, &Interrupt::none()).unwrap();
        assert!(whole.is_complete());
        let exact =
            read_within(path, &text, whole.tokens, &ByteCounter, &Interrupt::none()).unwrap();
        assert_eq!(exact, whole);
        assert!(whole.text.starts_with(&format!("# {}", text.title)));
        for block in &text.blocks {
            assert!(whole.text.contains(&block.text), "{name}: {}", block.text);
        }
    }
}

#[test]
fn no_budget_gives_more_tokens_than_its_limit() {
    let counters: [(&str, &dyn TokenCounter); 3] = [
        ("bytes", &ByteCounter),
        ("words", &words),
        ("thirds", &thirds),
    ];
    let mut documents: Vec<(&str, DocumentText)> = FIXTURES
        .iter()
        .map(|(name, source)| (*name, extract_text(source)))
        .collect();
    documents.push(("table.md", extract_text(TABLE)));
    let mut reads = 0;
    for (name, text) in &documents {
        for (label, counter) in counters {
            let full = read_within(name, text, usize::MAX, counter, &Interrupt::none())
                .unwrap()
                .tokens;
            for budget in (0..=full + 1).step_by(full / 97 + 1) {
                let path = *name;
                let first = read_within(path, text, budget, counter, &Interrupt::none()).unwrap();
                assert!(first.tokens <= budget, "{name} {label} {budget}");
                assert_eq!(first.tokens, counter.count(&first.text));
                assert_eq!(
                    first.is_complete(),
                    budget >= full,
                    "{name} {label} {budget}"
                );
                let again = read_within(path, text, budget, counter, &Interrupt::none()).unwrap();
                assert_eq!(again, first);
                reads += 1;
            }
        }
    }
    assert!(reads > 1_000, "{reads}");
}

#[test]
fn each_marker_names_the_blocks_that_it_leaves_out() {
    let (name, source) = FIXTURES[0];
    let text = extract_text(source);
    let path = name;
    let full = read_within(path, &text, usize::MAX, &ByteCounter, &Interrupt::none())
        .unwrap()
        .tokens;
    let mut kinds = Vec::new();
    for budget in (0..full).step_by(41) {
        let result = read_within(path, &text, budget, &ByteCounter, &Interrupt::none()).unwrap();
        let markers: Vec<&str> = result
            .text
            .match_indices(" -> read ")
            .map(|(at, arrow)| {
                let rest = &result.text[at + arrow.len()..];
                &rest[..rest.find(']').unwrap()]
            })
            .collect();
        let retries: Vec<&str> = result
            .omissions
            .iter()
            .filter(|omission| omission.kind != OmissionKind::Title)
            .map(|omission| omission.retry.as_str())
            .collect();
        if !result.text.is_empty() {
            assert_eq!(markers, retries, "{budget}");
        }
        for omission in &result.omissions {
            kinds.push(omission.kind);
            if omission.kind == OmissionKind::Title {
                assert_eq!(omission.retry, name);
                assert!(!result.text.starts_with('#') || result.text.starts_with("## "));
                continue;
            }
            let locator = omission.retry.strip_prefix("msa.txt#").unwrap();
            let start = text
                .blocks
                .iter()
                .position(|block| block.locator.as_str() == locator)
                .unwrap();
            match omission.kind {
                OmissionKind::Blocks => {
                    for omitted in &text.blocks[start..start + omission.count] {
                        let shown = match omitted.kind {
                            BlockKind::Body => omitted.text.clone(),
                            _ => format!("## {}", omitted.text),
                        };
                        assert!(!result.text.contains(&shown), "{budget} {locator}");
                    }
                }
                OmissionKind::Rest => {
                    let block = &text.blocks[start].text;
                    assert!(!result.text.contains(block.as_str()));
                    let lead = &block[..block.find(". ").unwrap()];
                    assert!(result.text.contains(lead), "{budget} {locator}");
                }
                OmissionKind::Rows | OmissionKind::Title => unreachable!(),
            }
        }
    }
    for kind in [
        OmissionKind::Title,
        OmissionKind::Blocks,
        OmissionKind::Rest,
    ] {
        assert!(kinds.contains(&kind), "{kind:?}");
    }
}

#[test]
fn headings_go_last_and_first_sentences_come_before_whole_paragraphs() {
    for (name, source) in FIXTURES {
        let text = extract_text(source);
        let path = name;
        let shortens: Vec<bool> = text
            .blocks
            .iter()
            .map(|block| {
                let alone = DocumentText {
                    blocks: vec![block.clone()],
                    ..DocumentText::default()
                };
                let budget = block.text.len() - 1;
                let read = read_within(path, &alone, budget, &ByteCounter, &Interrupt::none());
                read.unwrap().omissions[0].kind == OmissionKind::Rest
            })
            .collect();
        assert!(shortens.contains(&true), "{name}");
        let full = read_within(path, &text, usize::MAX, &ByteCounter, &Interrupt::none())
            .unwrap()
            .tokens;
        for budget in (0..full).step_by(17) {
            let result =
                read_within(path, &text, budget, &ByteCounter, &Interrupt::none()).unwrap();
            let mut omitted = vec![None; text.blocks.len()];
            for omission in &result.omissions {
                let Some((_, locator)) = omission.retry.split_once('#') else {
                    continue;
                };
                let start = text
                    .blocks
                    .iter()
                    .position(|block| block.locator.as_str() == locator)
                    .unwrap();
                for slot in &mut omitted[start..start + omission.count.max(1)] {
                    *slot = Some(omission.kind);
                }
            }
            let bodies: Vec<usize> = (0..text.blocks.len())
                .filter(|&at| text.blocks[at].kind == BlockKind::Body)
                .collect();
            let kept = bodies
                .iter()
                .take_while(|&&at| omitted[at] != Some(OmissionKind::Blocks))
                .count();
            assert!(
                bodies[kept..]
                    .iter()
                    .all(|&at| omitted[at] == Some(OmissionKind::Blocks)),
                "{name} {budget}: blocks go from the end"
            );
            let drops = omitted.contains(&Some(OmissionKind::Blocks));
            for &at in &bodies[..kept] {
                if drops && shortens[at] {
                    assert_eq!(omitted[at], Some(OmissionKind::Rest), "{name} {budget}");
                }
            }
            let heading_dropped = (0..text.blocks.len()).any(|at| {
                text.blocks[at].kind == BlockKind::Heading
                    && omitted[at] == Some(OmissionKind::Blocks)
            });
            if heading_dropped {
                assert_eq!(kept, 0, "{name} {budget}: headings go last");
            }
        }
    }
}

#[test]
fn a_long_table_keeps_its_header_and_its_first_and_last_rows() {
    let text = extract_text(TABLE);
    let frame = "# Invoice 2026-114\n\n## Line items\n\n\
                 | Item | Qty | Amount |\n|---|---|---|\n| Row 1 | 1 | 10.00 |\n\
                 [10 rows omitted -> read table.md#b2]\n| Row 12 | 12 | 120.00 |\n\n";
    let paragraph = "Payment is due in 30 days. Late payments bear interest at 1.5% per month.";
    let lead = "Payment is due in 30 days. [rest omitted -> read table.md#b3]";
    for expected in [format!("{frame}{paragraph}"), format!("{frame}{lead}")] {
        let read = read("table.md", &text, expected.len(), &ByteCounter);
        assert_eq!(read, expected);
    }
    let full = read("table.md", &text, usize::MAX, &ByteCounter);
    let one_short = read("table.md", &text, full.len() - 1, &ByteCounter);
    assert!(one_short.contains("| Row 6 | 6 | 60.00 |"));
    assert!(one_short.ends_with(lead));
}

#[test]
fn a_budget_too_small_for_a_marker_gives_no_text() {
    let text = extract_text(FIXTURES[0].1);
    let result = read_within("msa.txt", &text, 5, &ByteCounter, &Interrupt::none()).unwrap();
    assert_eq!(result.text, "");
    assert_eq!(result.tokens, 0);
    assert_eq!(result.omissions[0].kind, OmissionKind::Title);
    assert_eq!(result.omissions[1].retry, "msa.txt#b1");
    assert_eq!(result.omissions[1].count, text.blocks.len());
}

#[test]
fn a_marker_escapes_the_hash_and_percent_of_the_path() {
    let text = extract_text(FIXTURES[0].1);
    let path = "/tmp/q1#2 50%.txt";
    let result = read_within(path, &text, 5, &ByteCounter, &Interrupt::none()).unwrap();
    assert_eq!(result.omissions[0].retry, path);
    assert_eq!(result.omissions[1].retry, "/tmp/q1%232 50%25.txt#b1");
}

#[test]
fn an_indexed_document_reads_like_its_source() {
    let (name, source) = FIXTURES[1];
    let index = build_index(&IndexConfig::default(), &[(name, source)]);
    let indexed = index.document(name).unwrap().text();
    let source = extract_text(source);
    assert_eq!(indexed, source);
    for budget in [0, 100, 400, 1_000, usize::MAX] {
        assert_eq!(
            read(name, &indexed, budget, &ByteCounter),
            read(name, &source, budget, &ByteCounter)
        );
    }
}

#[test]
fn a_long_document_fits_each_budget() {
    let mut source = String::from("Annual report\n");
    for section in 0..500 {
        source.push_str(&format!("# Section {section}\n\n"));
        for paragraph in 0..9 {
            source.push_str(&format!(
                "Paragraph {paragraph} of section {section} opens here. It adds a second sentence.\n\n"
            ));
        }
    }
    let text = extract_text(&source);
    assert_eq!(text.blocks.len(), 5_000);
    let path = "report.md";
    for budget in [0, 2_000, 30_000, 300_000] {
        let result = read_within(path, &text, budget, &ByteCounter, &Interrupt::none()).unwrap();
        assert!(result.tokens <= budget);
        assert_eq!(result.text.is_empty(), budget == 0);
        assert!(!result.is_complete());
    }
}
