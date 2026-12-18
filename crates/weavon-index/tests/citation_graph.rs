//! The citation graph of a fixture of 50 papers and two contracts, checked
//! against the edge list that `tools/make_citation_fixture.py` renders the
//! papers from.

#![allow(clippy::unwrap_used, reason = "a failed step stops the test")]

mod common;

use std::collections::BTreeSet;

use weavon_ast::json::parse_value;
use weavon_core::CancelToken;
use weavon_index::{
    CitationGraph, CorpusIndex, DocumentText, IndexBuilder, IndexConfig, IndexError, Interrupt,
};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/citations/");

fn corpus() -> Vec<(String, String)> {
    let mut texts = Vec::new();
    for folder in ["contracts", "papers"] {
        let mut names: Vec<String> = std::fs::read_dir(format!("{FIXTURE}{folder}"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        for name in names {
            let text = std::fs::read_to_string(format!("{FIXTURE}{folder}/{name}")).unwrap();
            texts.push((format!("{folder}/{name}"), text));
        }
    }
    texts
}

fn index() -> CorpusIndex {
    let texts = corpus();
    let pairs: Vec<(&str, &str)> = texts
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    common::build_index(&IndexConfig::default(), &pairs)
}

fn rows(name: &str) -> Vec<Vec<String>> {
    std::fs::read_to_string(format!("{FIXTURE}{name}"))
        .unwrap()
        .lines()
        .skip(1)
        .map(|line| line.split('\t').map(str::to_owned).collect())
        .collect()
}

fn block(locator: &str) -> String {
    locator.split_once('#').unwrap().1.to_owned()
}

#[test]
fn the_edges_match_the_edge_list() {
    let graph = CitationGraph::build(&index(), &Interrupt::none()).unwrap();
    assert_eq!(graph.documents.len(), 52);
    let found: BTreeSet<Vec<String>> = graph
        .citations
        .iter()
        .map(|citation| {
            vec![
                citation.from.clone(),
                citation.to.clone(),
                citation.by.name().to_owned(),
            ]
        })
        .collect();
    let want: BTreeSet<Vec<String>> = rows("edges.tsv").into_iter().collect();
    let missing: Vec<_> = want.difference(&found).collect();
    let extra: Vec<_> = found.difference(&want).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "missing {missing:#?}\nextra {extra:#?}"
    );
    assert_eq!(graph.citations.len(), 106);
}

#[test]
fn each_reference_that_names_no_document_is_listed() {
    let graph = CitationGraph::build(&index(), &Interrupt::none()).unwrap();
    let mut found: Vec<Vec<String>> = graph
        .unresolved
        .iter()
        .map(|unresolved| {
            vec![
                unresolved.path.clone(),
                unresolved.kind.name().to_owned(),
                unresolved.place.text.clone(),
            ]
        })
        .collect();
    found.sort();
    assert_eq!(found, rows("unresolved.tsv"));
}

#[test]
fn each_cross_reference_reaches_its_heading() {
    let graph = CitationGraph::build(&index(), &Interrupt::none()).unwrap();
    let mut found: Vec<Vec<String>> = graph
        .cross_references
        .iter()
        .map(|reference| {
            vec![
                reference.path.clone(),
                reference.key.clone(),
                reference.from.text.clone(),
                block(&reference.from.locator),
                block(&reference.to),
            ]
        })
        .collect();
    found.sort();
    assert_eq!(found, rows("cross_references.tsv"));
}

#[test]
fn markers_and_author_year_citations_point_at_their_edges() {
    let graph = CitationGraph::build(&index(), &Interrupt::none()).unwrap();
    for citation in &graph.citations {
        let inline = citation.from == "papers/p34.txt" || citation.from.starts_with("contracts/");
        assert_eq!(
            citation.mentions.is_empty(),
            inline,
            "{} -> {}",
            citation.from,
            citation.to
        );
    }
    let edge = |from: &str, to: &str| {
        graph
            .citations
            .iter()
            .find(|citation| citation.from == from && citation.to == to)
            .unwrap()
    };
    let mentions: Vec<&str> = edge("papers/p33.txt", "papers/p32.txt")
        .mentions
        .iter()
        .map(|mention| mention.text.as_str())
        .collect();
    assert_eq!(mentions, ["Lindqvist et al., 2018"]);
    let mentions: Vec<&str> = edge("papers/p33.txt", "papers/p29.txt")
        .mentions
        .iter()
        .map(|mention| mention.text.as_str())
        .collect();
    assert_eq!(mentions, ["Wright and Kovac (2017)"]);
    let inline = edge("papers/p34.txt", "papers/p08.txt");
    assert_eq!(inline.place.text, "10.5555/wv.2012.0008");
    let title = edge("contracts/sow.txt", "contracts/msa.txt");
    assert_eq!(title.place.text, "Master Services Agreement");
}

#[test]
fn json_and_dot_are_stable_and_well_formed() {
    let index = index();
    let graph = CitationGraph::build(&index, &Interrupt::none()).unwrap();
    let again = CitationGraph::build(&index, &Interrupt::none()).unwrap();
    assert_eq!(graph, again);
    let json = graph.to_json();
    assert_eq!(json, again.to_json());
    assert!(json.starts_with(r#"{"schema":"weavon.citations","schema_version":"1.0","#));
    assert!(
        graph
            .documents
            .iter()
            .any(|document| document.doi.is_none())
    );
    assert!(!json.contains("null"), "{json}");
    let tape = parse_value(&json, 64).unwrap();
    let count = |key: &str| tape.root().lookup(key).unwrap().items().count();
    assert_eq!(count("citations"), graph.citations.len());
    assert_eq!(count("cross_references"), graph.cross_references.len());
    let dot = graph.to_dot();
    assert!(dot.starts_with("digraph citations {\n") && dot.ends_with("}\n"));
    assert!(dot.contains("  \"contracts/sow.txt\" -> \"contracts/msa.txt\" [label=\"title\"];\n"));
    assert_eq!(
        dot.matches(" -> ").count(),
        graph.citations.len() + graph.cross_references.len()
    );
    assert_eq!(dot.matches('{').count(), dot.matches('}').count());
}

#[test]
fn dot_labels_escape_quotes_and_backslashes() {
    let index = common::build_index(
        &IndexConfig::default(),
        &[
            (
                "a.txt",
                "Title \"A\" \\ One Two\n\nSee [1].\n\n# References\n\n[1] Z. Zed. Plain Paper Title Here. 2020.",
            ),
            ("b.txt", "Plain Paper Title Here\n\nText."),
        ],
    );
    let dot = CitationGraph::build(&index, &Interrupt::none())
        .unwrap()
        .to_dot();
    assert!(
        dot.contains("[label=\"Title \\\"A\\\" \\\\ One Two\"]"),
        "{dot}"
    );
    assert!(dot.contains("\"a.txt\" -> \"b.txt\""));
}

#[test]
fn a_first_block_that_repeats_the_title_is_not_a_block_of_the_front_matter() {
    let title = "Curriculum Learning Models";
    let mut cited = common::source_document("a.txt", "");
    cited.text = DocumentText::from_plain_text(
        "text",
        title,
        "Curriculum Learning Models\n\nKim, Lima\n\nDOI: 10.5555/wv.1\n\narXiv:1105.10148\n\nText.",
    );
    let citing = common::source_document(
        "b.txt",
        "Other Paper\n\nSee [1].\n\n# References\n\n[1] K. Kim. A Paper. arXiv:1105.10148",
    );
    let mut builder = IndexBuilder::new(IndexConfig::default());
    builder.insert(cited).unwrap();
    builder.insert(citing).unwrap();
    let index = builder.build(&Interrupt::none()).unwrap();
    let graph = CitationGraph::build(&index, &Interrupt::none()).unwrap();
    assert_eq!(graph.documents[0].doi.as_deref(), Some("10.5555/wv.1"));
    assert_eq!(graph.documents[0].arxiv.as_deref(), Some("1105.10148"));
    let edges: Vec<_> = graph
        .citations
        .iter()
        .map(|citation| {
            (
                citation.from.as_str(),
                citation.to.as_str(),
                citation.by.name(),
            )
        })
        .collect();
    assert_eq!(edges, [("b.txt", "a.txt", "arxiv")]);
}

#[test]
fn a_cancelled_interrupt_stops_the_build() {
    let token = CancelToken::new();
    token.cancel();
    let result = CitationGraph::build(&index(), &Interrupt::none().with_cancel(token));
    assert!(matches!(result, Err(IndexError::Cancelled)));
}
