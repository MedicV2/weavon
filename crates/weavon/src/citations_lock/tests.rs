use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};

use weavon_ast::{MetaValue, Text};
use weavon_core::{Context, Host};
#[cfg(feature = "format-markdown")]
use {
    weavon_ast::Pandoc,
    weavon_core::{ReaderOptions, SourceMap, Sources, default_extensions},
};

use super::fetch::{fetch_url, parse_arxiv, parse_open_library, xml_text};
use super::*;

/// The state of a [`MockHost`] that the test can read after a run.
#[derive(Default)]
struct State {
    files: BTreeMap<String, Vec<u8>>,
    replies: BTreeMap<String, String>,
    fetched: Vec<String>,
    reads: usize,
    writes: usize,
}

/// A host with files in memory and canned network replies.
struct MockHost {
    state: Arc<Mutex<State>>,
    sandboxed: bool,
}

impl Host for MockHost {
    fn is_sandboxed(&self) -> bool {
        self.sandboxed
    }

    fn read_file(&mut self, path: &str) -> io::Result<Vec<u8>> {
        let mut state = self.state.lock().unwrap();
        state.reads += 1;
        state
            .files
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path.to_owned()))
    }

    fn file_exists(&mut self, path: &str) -> bool {
        self.state.lock().unwrap().files.contains_key(path)
    }

    fn write_file(&mut self, path: &str, contents: &[u8]) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        state.writes += 1;
        state.files.insert(path.to_owned(), contents.to_vec());
        Ok(())
    }

    fn fetch_url(
        &mut self,
        url: &str,
        _headers: &[(Text, Text)],
    ) -> weavon_core::Result<(Vec<u8>, Option<Text>)> {
        let mut state = self.state.lock().unwrap();
        state.fetched.push(url.to_owned());
        if self.sandboxed {
            return Err(Error::Http {
                url: url.into(),
                message: "sandbox".into(),
            });
        }
        match state.replies.get(url) {
            Some(body) => Ok((body.as_bytes().to_vec(), Some("application/json".into()))),
            None => Err(Error::Http {
                url: url.into(),
                message: "404".into(),
            }),
        }
    }
}

fn mock(sandboxed: bool) -> (Context, Arc<Mutex<State>>) {
    let state = Arc::new(Mutex::new(State::default()));
    let host = MockHost {
        state: Arc::clone(&state),
        sandboxed,
    };
    (Context::new(Box::new(host)), state)
}

/// Reads Markdown and records its source for spans.
#[cfg(feature = "format-markdown")]
fn markdown(text: &str, context: &mut Context) -> Pandoc {
    let reader = crate::formats::text_reader("markdown").unwrap();
    let mut options = ReaderOptions::default();
    options.extensions = default_extensions("markdown");
    let sources = Sources::from_text(text);
    *context.source_map_mut() = SourceMap::from_sources(&sources);
    reader.read(&sources, &options, context).unwrap()
}

fn sample_entry() -> LockEntry {
    LockEntry {
        id: "doi:10.1000/xyz".to_owned(),
        entry_type: "article-journal".to_owned(),
        title: "A study of \"quoted\" things".to_owned(),
        authors: vec![
            ("Doe".to_owned(), "Jane".to_owned()),
            ("Roe".to_owned(), String::new()),
        ],
        year: Some(2020),
        container_title: Some("Journal of Tests".to_owned()),
        volume: Some("12".to_owned()),
        issue: Some("3".to_owned()),
        page: Some("45-67".to_owned()),
        doi: Some("10.1000/xyz".to_owned()),
        ..LockEntry::default()
    }
}

fn lockfile_with(entries: &[LockEntry]) -> CitationLockfile {
    CitationLockfile {
        version: LOCKFILE_VERSION,
        entries: entries.iter().map(|e| (e.id.clone(), e.clone())).collect(),
    }
}

#[cfg(feature = "format-markdown")]
fn options(mode: ResolveCitationsMode) -> CitationLockOptions {
    CitationLockOptions {
        mode,
        lockfile_path: "refs.lock.json".to_owned(),
    }
}

#[test]
fn persistent_ids_are_normalized() {
    assert_eq!(
        parse_persistent_id("doi:10.1000/xyz"),
        Some(("doi", "10.1000/xyz".into()))
    );
    assert_eq!(
        parse_persistent_id("DOI:10.1000/XYZ"),
        Some(("doi", "10.1000/xyz".into()))
    );
    assert_eq!(
        parse_persistent_id("doi:https://doi.org/10.1000/ABC"),
        Some(("doi", "10.1000/abc".into()))
    );
    assert_eq!(parse_persistent_id("doi:11.1000/x"), None);
    assert_eq!(
        parse_persistent_id("arXiv:2101.00001V2"),
        Some(("arxiv", "2101.00001v2".into()))
    );
    assert_eq!(
        parse_persistent_id("arxiv:hep-th/9901001"),
        Some(("arxiv", "hep-th/9901001".into()))
    );
    assert_eq!(
        parse_persistent_id("PMID:12345678"),
        Some(("pmid", "12345678".into()))
    );
    assert_eq!(parse_persistent_id("pmid:12a"), None);
    assert_eq!(
        parse_persistent_id("isbn:978-0-13-468599-1"),
        Some(("isbn", "9780134685991".into()))
    );
    assert_eq!(
        parse_persistent_id("ISBN:0-306-40615-x"),
        Some(("isbn", "030640615X".into()))
    );
    assert_eq!(parse_persistent_id("isbn:123"), None);
    assert_eq!(parse_persistent_id("smith2020"), None);
    assert_eq!(parse_persistent_id("fig:plot"), None);
    for value in ["off", "lockfile", "update"] {
        assert_eq!(ResolveCitationsMode::parse(value).unwrap().as_str(), value);
    }
    assert_eq!(ResolveCitationsMode::parse("on"), None);
    assert_eq!(ResolveCitationsMode::default(), ResolveCitationsMode::Off);
    assert_eq!(
        CitationLockOptions::default().lockfile_path,
        "weavon-citations.lock.json"
    );
}

#[test]
fn the_lockfile_round_trips_with_sorted_keys() {
    let mut second = sample_entry();
    second.id = "arxiv:2101.00001".to_owned();
    second.arxiv = Some("2101.00001".to_owned());
    second.doi = None;
    let lockfile = lockfile_with(&[sample_entry(), second]);
    let json = lockfile.to_json();
    assert!(json.find("\"arxiv:2101.00001\"").unwrap() < json.find("\"doi:10.1000/xyz\"").unwrap());
    // Byte order puts the uppercase CSL keys first.
    assert!(
        json.contains("\"DOI\": \"10.1000/xyz\",\n      \"author\""),
        "{json}"
    );
    assert!(json.contains("\"title\": \"A study of \\\"quoted\\\" things\""));
    assert!(json.contains("\"issued\": {\"date-parts\": [[2020]]}"));
    assert!(json.ends_with("\"version\": 1\n}\n"));
    let back = CitationLockfile::from_json(&json).unwrap();
    assert_eq!(back, lockfile);
    assert_eq!(back.to_json(), json);
    assert!(CitationLockfile::from_json("[]").is_err());
    assert!(CitationLockfile::from_json("{\"version\": 9, \"entries\": {}}").is_err());
    assert!(CitationLockfile::from_json("{").is_err());
    assert_eq!(
        CitationLockfile::from_json("{}").unwrap(),
        CitationLockfile::default()
    );
}

#[cfg(feature = "format-markdown")]
#[test]
fn off_mode_does_no_file_or_network_access() {
    let (mut context, state) = mock(false);
    let mut doc = markdown("See @doi:10.1000/xyz.", &mut context);
    let before = doc.clone();
    let stats =
        resolve_document_citations(&mut doc, &options(ResolveCitationsMode::Off), &mut context)
            .unwrap();
    assert_eq!(stats, CitationResolveStats::default());
    assert_eq!(doc, before);
    let state = state.lock().unwrap();
    assert_eq!((state.reads, state.writes, state.fetched.len()), (0, 0, 0));
}

#[cfg(all(feature = "citeproc", feature = "format-markdown"))]
#[test]
fn lockfile_mode_adds_references_that_citeproc_formats() {
    let (mut context, state) = mock(false);
    state.lock().unwrap().files.insert(
        "refs.lock.json".to_owned(),
        lockfile_with(&[sample_entry()]).to_json().into_bytes(),
    );
    let mut doc = markdown("See [@doi:10.1000/xyz] and @smith.\n", &mut context);
    let stats = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Lockfile),
        &mut context,
    )
    .unwrap();
    assert_eq!(
        stats,
        CitationResolveStats {
            keys: 1,
            locked: 1,
            fetched: 0,
            injected: 1
        }
    );
    {
        let state = state.lock().unwrap();
        assert!(state.fetched.is_empty(), "lockfile mode makes no request");
        assert_eq!(state.writes, 0);
    }
    let Some(MetaValue::MetaList(references)) = doc.meta.get("references") else {
        panic!("{:?}", doc.meta);
    };
    assert_eq!(references.len(), 1);
    // A second run adds no second reference.
    let stats = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Lockfile),
        &mut context,
    )
    .unwrap();
    assert_eq!(stats.injected, 0);
    // The citation processor formats the reference with no bibliography file.
    let mut find = |_: &mut Context, _: &str| None;
    let mut yaml = |_: &mut Context, _: &str, _: &str| Ok(Vec::new());
    let hooks = weavon_citeproc::filter::Hooks {
        find_resource: &mut find,
        yaml_references: &mut yaml,
        bib_references: None,
    };
    weavon_citeproc::filter::process_citations(&mut context, &mut doc, hooks).unwrap();
    let text = weavon_ast::json::to_json(&doc);
    assert!(text.contains("\"Doe\""), "{text}");
    assert!(text.contains("\"2020\""), "{text}");
    assert!(text.contains("Journal"), "{text}");
    assert!(text.contains("\"refs\""), "the bibliography: {text}");
}

#[cfg(feature = "format-markdown")]
#[test]
fn lockfile_mode_fails_for_a_missing_key_with_its_span() {
    let (mut context, state) = mock(false);
    state.lock().unwrap().files.insert(
        "refs.lock.json".to_owned(),
        lockfile_with(&[sample_entry()]).to_json().into_bytes(),
    );
    let source = "Text [@doi:10.1000/xyz; @pmid:999].\n";
    let mut doc = markdown(source, &mut context);
    let error = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Lockfile),
        &mut context,
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "the citation @pmid:999 is not in the lockfile refs.lock.json"
    );
    let diagnostic = &context.diagnostics()[0];
    assert_eq!(diagnostic.code, "E_CITATION_UNLOCKED");
    let span = diagnostic.primary.expect("a span");
    assert_eq!(&source[span.start as usize..span.end as usize], "@pmid:999");
    assert!(state.lock().unwrap().fetched.is_empty());
    // A missing lockfile reports each key.
    let (mut context, _) = mock(false);
    let mut doc = markdown("[@doi:10.1000/a; @isbn:9780134685991]", &mut context);
    let error = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Lockfile),
        &mut context,
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("(2 keys are missing)"),
        "{error}"
    );
    assert_eq!(context.diagnostics().len(), 2);
}

const CROSSREF: &str = r#"{"status":"ok","message":{"DOI":"10.1000/XYZ","type":"journal-article",
  "title":["Deep  results"],"author":[{"given":"Ada","family":"Lovelace"},{"name":"Group"}],
  "container-title":["Annals of Tests"],"volume":"7","issue":"1","page":"1-9",
  "URL":"https://doi.org/10.1000/xyz","published-print":{"date-parts":[[2019,5]]}}}"#;

const ARXIV: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>ArXiv Query</title>
  <entry>
    <id>http://arxiv.org/abs/2101.00001v1</id>
    <published>2021-01-01T00:00:00Z</published>
    <title>Attention &amp; Things:
      A Survey</title>
    <author><name>Alan Turing</name></author>
    <author><name>Grace B. Hopper</name></author>
    <arxiv:doi xmlns:arxiv="http://arxiv.org/schemas/atom">10.5555/ABC</arxiv:doi>
  </entry>
</feed>"#;

const PUBMED: &str = r#"{"id":"pmid:12345","type":"article-journal","title":"Cells",
  "author":[{"family":"Curie","given":"Marie"}],"container-title":"Nature",
  "issued":{"date-parts":[[1903]]},"PMID":"12345"}"#;

const OPEN_LIBRARY: &str = r#"{"title":"The Book","subtitle":"Second Part","publish_date":"March 2004",
  "authors":[{"key":"/authors/OL1A"}],"isbn_13":["9780134685991"]}"#;

fn add_replies(state: &Arc<Mutex<State>>) {
    let mut state = state.lock().unwrap();
    for (url, body) in [
        ("https://api.crossref.org/works/10.1000/xyz", CROSSREF),
        (
            "https://export.arxiv.org/api/query?id_list=2101.00001",
            ARXIV,
        ),
        (
            "https://api.ncbi.nlm.nih.gov/lit/ctxp/v1/pubmed/?format=csl&id=12345",
            PUBMED,
        ),
        (
            "https://openlibrary.org/isbn/9780134685991.json",
            OPEN_LIBRARY,
        ),
        (
            "https://openlibrary.org/authors/OL1A.json",
            r#"{"name":"Joshua Bloch"}"#,
        ),
    ] {
        state.replies.insert(url.to_owned(), body.to_owned());
    }
}

#[cfg(feature = "format-markdown")]
const UPDATE_SOURCE: &str =
    "[@doi:10.1000/XYZ; @arxiv:2101.00001; @pmid:12345; @isbn:978-0-13-468599-1; @plain]\n";

#[cfg(feature = "format-markdown")]
#[test]
fn update_mode_fetches_missing_keys_and_writes_a_stable_lockfile() {
    let (mut context, state) = mock(false);
    add_replies(&state);
    let mut doc = markdown(UPDATE_SOURCE, &mut context);
    let stats = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Update),
        &mut context,
    )
    .unwrap();
    assert_eq!(
        stats,
        CitationResolveStats {
            keys: 4,
            locked: 0,
            fetched: 4,
            injected: 4
        }
    );
    let written = {
        let state = state.lock().unwrap();
        assert_eq!(state.fetched.len(), 5, "{:?}", state.fetched);
        assert_eq!(state.writes, 1);
        String::from_utf8(state.files["refs.lock.json"].clone()).unwrap()
    };
    let lockfile = CitationLockfile::from_json(&written).unwrap();
    let keys: Vec<&str> = lockfile.entries.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "arxiv:2101.00001",
            "doi:10.1000/xyz",
            "isbn:9780134685991",
            "pmid:12345"
        ]
    );
    let doi = &lockfile.entries["doi:10.1000/xyz"];
    assert_eq!(doi.entry_type, "article-journal");
    assert_eq!(doi.title, "Deep results");
    assert_eq!(doi.authors, [("Lovelace".to_owned(), "Ada".to_owned())]);
    assert_eq!(doi.year, Some(2019));
    assert_eq!(doi.container_title.as_deref(), Some("Annals of Tests"));
    let arxiv = &lockfile.entries["arxiv:2101.00001"];
    assert_eq!(arxiv.title, "Attention & Things: A Survey");
    assert_eq!(
        arxiv.authors,
        [
            ("Turing".to_owned(), "Alan".to_owned()),
            ("Hopper".to_owned(), "Grace B.".to_owned())
        ]
    );
    assert_eq!(arxiv.year, Some(2021));
    assert_eq!(arxiv.doi.as_deref(), Some("10.5555/abc"));
    let pmid = &lockfile.entries["pmid:12345"];
    assert_eq!((pmid.title.as_str(), pmid.year), ("Cells", Some(1903)));
    let isbn = &lockfile.entries["isbn:9780134685991"];
    assert_eq!(isbn.title, "The Book: Second Part");
    assert_eq!(isbn.authors, [("Bloch".to_owned(), "Joshua".to_owned())]);
    assert_eq!((isbn.entry_type.as_str(), isbn.year), ("book", Some(2004)));
    // The reference ids are the keys as the document writes them.
    let Some(MetaValue::MetaList(references)) = doc.meta.get("references") else {
        panic!("{:?}", doc.meta);
    };
    let ids: Vec<String> = references
        .iter()
        .filter_map(|item| match item {
            MetaValue::MetaMap(map) => map
                .get("id")
                .map(|v| weavon_core::shared::stringify_meta(v).into_string()),
            _ => None,
        })
        .collect();
    assert_eq!(
        ids,
        [
            "doi:10.1000/XYZ",
            "arxiv:2101.00001",
            "pmid:12345",
            "isbn:978-0-13-468599-1"
        ]
    );
    // A second run fetches nothing and does not write the file again.
    let mut again = markdown(UPDATE_SOURCE, &mut context);
    let stats = resolve_document_citations(
        &mut again,
        &options(ResolveCitationsMode::Update),
        &mut context,
    )
    .unwrap();
    assert_eq!((stats.locked, stats.fetched, stats.injected), (4, 0, 4));
    let state = state.lock().unwrap();
    assert_eq!((state.fetched.len(), state.writes), (5, 1));
    assert_eq!(
        String::from_utf8(state.files["refs.lock.json"].clone()).unwrap(),
        written
    );
    assert_eq!(again.meta, doc.meta);
}

#[cfg(feature = "format-markdown")]
#[test]
fn update_mode_reports_a_failed_fetch() {
    let (mut context, state) = mock(false);
    let mut doc = markdown("[@doi:10.1000/none]", &mut context);
    let error = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Update),
        &mut context,
    )
    .unwrap_err();
    assert!(error.to_string().contains("doi:10.1000/none"), "{error}");
    assert_eq!(context.diagnostics()[0].code, "E_CITATION_FETCH");
    assert_eq!(state.lock().unwrap().writes, 0);
}

#[cfg(feature = "format-markdown")]
#[test]
fn sandboxed_and_offline_hosts_make_no_update_request() {
    let (mut context, state) = mock(true);
    add_replies(&state);
    let mut doc = markdown(UPDATE_SOURCE, &mut context);
    let error = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Update),
        &mut context,
    )
    .unwrap_err();
    assert!(error.to_string().contains("--sandbox"), "{error}");
    assert_eq!(context.diagnostics()[0].code, "E_CITATION_NETWORK");
    {
        let state = state.lock().unwrap();
        assert!(state.fetched.is_empty());
        assert_eq!(state.writes, 0);
    }
    // The pure host has no network: the request fails and nothing is written.
    let mut context = Context::new(Box::new(weavon_core::PureHost::default()));
    let mut doc = markdown("[@doi:10.1000/xyz]", &mut context);
    let error = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Update),
        &mut context,
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("network access is not available"),
        "{error}"
    );
    assert!(context.host().read_file("refs.lock.json").is_err());
}

#[cfg(feature = "format-markdown")]
#[test]
fn existing_references_are_kept() {
    let (mut context, state) = mock(false);
    state.lock().unwrap().files.insert(
        "refs.lock.json".to_owned(),
        lockfile_with(&[sample_entry()]).to_json().into_bytes(),
    );
    let mut doc = markdown(
        "---\nreferences:\n- id: doi:10.1000/xyz\n  title: Mine\n---\n[@doi:10.1000/xyz]\n",
        &mut context,
    );
    let stats = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Lockfile),
        &mut context,
    )
    .unwrap();
    assert_eq!(stats.injected, 0);
    let Some(MetaValue::MetaList(references)) = doc.meta.get("references") else {
        panic!("{:?}", doc.meta);
    };
    assert_eq!(references.len(), 1);
}

#[test]
fn non_ascii_isbn_and_traversal_ids_are_rejected() {
    // A multi-byte character must not split a byte slice.
    for key in ["isbn:12345678é", "isbn:1234567éé", "isbn:123456789é12"] {
        assert_eq!(parse_persistent_id(key), None, "{key}");
    }
    for key in [
        "doi:10.1000/../../evil",
        "doi:10.1000/../../evil?foo=bar",
        "doi:10.1000/",
        "doi:10.x/y",
        "doi:10.123/short-registrant",
        "doi:10.1000/a//b",
        "doi:10.1000/./x",
        "doi:10.1000/a#b",
        "doi:10.1000/a&b",
        "doi:10.1000/a\\b",
        "doi:10.1000/a..b",
        "arxiv:../../evil",
        "arxiv:2101.00001/../x",
        "arxiv:-hep/9901001",
        "arxiv:hep-/9901001",
        "arxiv:hep-th/99010",
        "arxiv:2101.1",
        "arxiv:abc",
    ] {
        assert_eq!(parse_persistent_id(key), None, "{key}");
    }
    let long = format!("doi:10.1000/{}", "x".repeat(257));
    assert_eq!(parse_persistent_id(&long), None);
    assert_eq!(
        parse_persistent_id("doi:10.1000.5/abc/def"),
        Some(("doi", "10.1000.5/abc/def".into()))
    );
    assert_eq!(
        parse_persistent_id("arxiv:math.GT/0309136v2"),
        Some(("arxiv", "math.gt/0309136v2".into()))
    );
    assert_eq!(
        parse_persistent_id("arxiv:solv-int/9901001"),
        Some(("arxiv", "solv-int/9901001".into()))
    );
    // The DOI suffix is one path part and the arXiv identifier one query value.
    assert_eq!(
        fetch_url("doi", "10.1000/abc/def"),
        "https://api.crossref.org/works/10.1000/abc%2Fdef"
    );
    assert_eq!(
        fetch_url("doi", "10.1000/xyz"),
        "https://api.crossref.org/works/10.1000/xyz"
    );
    assert_eq!(
        fetch_url("arxiv", "hep-th/9901001"),
        "https://export.arxiv.org/api/query?id_list=hep-th%2F9901001"
    );
}

#[test]
fn entity_scans_take_linear_time() {
    let start = std::time::Instant::now();
    let text = "&".repeat(100_000);
    assert_eq!(xml_text(&text), text);
    let text = "&amp".repeat(25_000);
    assert_eq!(xml_text(&text), text);
    if std::env::var_os("WEAVON_TIMING").is_some() {
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
    }
    assert_eq!(xml_text("a &amp; b &#x41;&#66; &bad"), "a & b AB &bad");
}

#[test]
fn lockfile_urls_and_arxiv_ids_are_validated() {
    let json = r#"{"entries": {"doi:10.1000/xyz": {"type": "article", "title": "T",
        "URL": "javascript:alert(1)", "arxiv": "../../evil"}}, "version": 1}"#;
    let lockfile = CitationLockfile::from_json(json).unwrap();
    let entry = &lockfile.entries["doi:10.1000/xyz"];
    assert_eq!((entry.url.as_deref(), entry.arxiv.as_deref()), (None, None));
    let MetaValue::MetaMap(meta) = entry.to_meta("doi:10.1000/xyz") else {
        panic!();
    };
    assert!(!meta.contains_key("URL"), "{meta:?}");
    // An entry that a caller builds is checked again.
    let mut built = sample_entry();
    built.url = Some("javascript:alert(1)".to_owned());
    built.arxiv = Some("../../evil".to_owned());
    let MetaValue::MetaMap(meta) = built.to_meta("x") else {
        panic!();
    };
    assert!(!meta.contains_key("URL"), "{meta:?}");
    built.url = None;
    built.arxiv = Some("2101.00001".to_owned());
    let MetaValue::MetaMap(meta) = built.to_meta("x") else {
        panic!();
    };
    assert_eq!(
        meta.get("URL"),
        Some(&MetaValue::MetaString(
            "https://arxiv.org/abs/2101.00001".into()
        ))
    );
    built.url = Some("https://example.org/a b".to_owned());
    let MetaValue::MetaMap(meta) = built.to_meta("x") else {
        panic!();
    };
    assert_eq!(
        meta.get("URL"),
        Some(&MetaValue::MetaString(
            "https://arxiv.org/abs/2101.00001".into()
        ))
    );
}

#[test]
fn open_library_skips_empty_and_repeated_author_keys() {
    let (mut context, state) = mock(false);
    add_replies(&state);
    let edition = r#"{"title":"The Book","authors":[{"key":"/authors/"},
        {"key":"/authors/OL1A"},{"key":"/authors/OL1A"},
        {"key":"/authors/OL0123456789012345678901234567890123A"}]}"#;
    let entry = parse_open_library("isbn:9780134685991", edition, &mut context).unwrap();
    assert_eq!(entry.authors, [("Bloch".to_owned(), "Joshua".to_owned())]);
    assert_eq!(
        state.lock().unwrap().fetched,
        ["https://openlibrary.org/authors/OL1A.json"]
    );
    // A cancelled conversion makes no author request.
    let (mut context, state) = mock(false);
    add_replies(&state);
    let token = weavon_core::CancelToken::new();
    token.cancel();
    context.set_cancel_token(Some(token));
    assert!(parse_open_library("isbn:9780134685991", edition, &mut context).is_err());
    assert!(state.lock().unwrap().fetched.is_empty());
}

#[test]
fn arxiv_authors_need_a_tag_boundary() {
    let mut authors = String::from("<author-info>x</author-info>");
    for index in 0..150 {
        authors.push_str(&format!(
            "<author><name>Given{index} Family{index}</name></author>"
        ));
    }
    let feed = format!("<feed><entry><title>T</title>{authors}</entry></feed>");
    let entry = parse_arxiv("arxiv:2101.00001", &feed).unwrap();
    assert_eq!(entry.authors.len(), 150);
    assert_eq!(
        entry.authors[0],
        ("Family0".to_owned(), "Given0".to_owned())
    );
    assert_eq!(
        entry.authors[149],
        ("Family149".to_owned(), "Given149".to_owned())
    );
}

#[cfg(feature = "format-markdown")]
#[test]
fn limits_bound_the_lockfile_and_the_replies() {
    let (mut context, state) = mock(false);
    state.lock().unwrap().files.insert(
        "refs.lock.json".to_owned(),
        lockfile_with(&[sample_entry()]).to_json().into_bytes(),
    );
    context.limits.max_input_size = 16;
    let mut doc = markdown("[@doi:10.1000/xyz]", &mut context);
    let error = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Lockfile),
        &mut context,
    )
    .unwrap_err();
    assert!(error.to_string().contains("refs.lock.json"), "{error}");
    // A reply over the resource limit is not parsed.
    let (mut context, state) = mock(false);
    add_replies(&state);
    context.limits.max_resource_size = 16;
    let mut doc = markdown("[@doi:10.1000/xyz]", &mut context);
    let error = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Update),
        &mut context,
    )
    .unwrap_err();
    // The default `Host::fetch` stops the reply first: "the response exceeds 16 bytes".
    assert!(error.to_string().contains("16 bytes"), "{error}");
    assert_eq!(context.diagnostics()[0].code, "E_CITATION_FETCH");
}

#[cfg(feature = "format-markdown")]
#[test]
fn a_lockfile_that_is_not_utf8_gives_the_diagnostic() {
    let (mut context, state) = mock(false);
    state
        .lock()
        .unwrap()
        .files
        .insert("refs.lock.json".to_owned(), vec![0xff, 0xfe, b'{']);
    let mut doc = markdown("[@doi:10.1000/xyz]", &mut context);
    let error = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Lockfile),
        &mut context,
    )
    .unwrap_err();
    assert!(error.to_string().contains("not UTF-8"), "{error}");
    assert_eq!(context.diagnostics()[0].code, "E_CITATION_LOCKFILE");
}

/// A new empty folder for a test that uses the real file system.
fn scratch_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "weavon-citations-lock-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The names in a folder, without the `._` files of macOS.
fn names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| !name.starts_with("._"))
        .collect();
    names.sort();
    names
}

#[test]
fn the_lockfile_write_replaces_a_file_and_refuses_a_link() {
    let dir = scratch_dir("write");
    let path = dir.join("refs.lock.json");
    let path_text = path.to_str().unwrap();
    let mut host = weavon_core::NativeHost;
    std::fs::write(&path, b"old").unwrap();
    crate::util::replace_file(&mut host, path_text, b"new", false).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
    // The new file was renamed: no other file stays in the folder.
    assert_eq!(names(&dir), ["refs.lock.json"]);
    // A host in memory gets the same result.
    let mut pure = weavon_core::PureHost::default();
    crate::util::replace_file(&mut pure, "a/refs.lock.json", b"x", false).unwrap();
    assert_eq!(pure.read_file("a/refs.lock.json").unwrap(), b"x");
    assert_eq!(pure.list_directory("a").unwrap(), ["refs.lock.json"]);
    #[cfg(unix)]
    {
        let target = dir.join("target.txt");
        std::fs::write(&target, b"keep").unwrap();
        let link = dir.join("link.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let error = crate::util::replace_file(&mut host, link.to_str().unwrap(), b"evil", false)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A network host that implements only [`Host::fetch`], as a real host
/// does: it records the URL and the `Accept` header of each request, and
/// gives a redirect, a reply or a status from its table.
#[cfg(feature = "format-markdown")]
#[derive(Default)]
struct FetchState {
    replies: BTreeMap<String, (u16, String)>,
    requests: Vec<(String, String, u32)>,
}

#[cfg(feature = "format-markdown")]
struct FetchHost(Arc<Mutex<FetchState>>);

#[cfg(feature = "format-markdown")]
impl Host for FetchHost {
    fn supports_single_hop_fetch(&self) -> bool {
        true
    }

    fn fetch(
        &mut self,
        request: &weavon_core::FetchRequest<'_>,
    ) -> weavon_core::Result<weavon_core::FetchResponse> {
        let mut state = self.0.lock().unwrap();
        let accept = request
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("accept"))
            .map(|(_, value)| value.to_string())
            .unwrap_or_default();
        state
            .requests
            .push((request.url.to_owned(), accept, request.max_redirects));
        let Some((status, text)) = state.replies.get(request.url).cloned() else {
            return Err(Error::Http {
                url: request.url.into(),
                message: "could not resolve the host".into(),
            });
        };
        let redirect = (300..400).contains(&status);
        Ok(weavon_core::FetchResponse {
            status,
            body: if redirect {
                Vec::new()
            } else {
                text.clone().into_bytes()
            },
            content_type: None,
            final_url: request.url.into(),
            location: redirect.then(|| text.into()),
        })
    }
}

/// A host with the files of a [`MockHost`] and the network of a
/// [`weavon_core::PolicyHost`] over a [`FetchHost`]: the policy permits the
/// four services and refuses each other host.
#[cfg(feature = "format-markdown")]
struct CitationHost {
    files: MockHost,
    network: weavon_core::PolicyHost<FetchHost>,
}

#[cfg(feature = "format-markdown")]
impl Host for CitationHost {
    fn read_file(&mut self, path: &str) -> io::Result<Vec<u8>> {
        self.files.read_file(path)
    }

    fn file_exists(&mut self, path: &str) -> bool {
        self.files.file_exists(path)
    }

    fn write_file(&mut self, path: &str, contents: &[u8]) -> io::Result<()> {
        self.files.write_file(path, contents)
    }

    fn fetch(
        &mut self,
        request: &weavon_core::FetchRequest<'_>,
    ) -> weavon_core::Result<weavon_core::FetchResponse> {
        self.network.fetch(request)
    }
}

#[cfg(feature = "format-markdown")]
fn fetch_mock() -> (Context, Arc<Mutex<FetchState>>) {
    let state = Arc::new(Mutex::new(FetchState::default()));
    let mut policy = weavon_core::CapabilityPolicy::deny_all();
    for host in [
        "api.crossref.org",
        "export.arxiv.org",
        "api.ncbi.nlm.nih.gov",
        "openlibrary.org",
    ] {
        policy = policy.allow_network_host(host);
    }
    policy.sandboxed = false;
    let host = CitationHost {
        files: MockHost {
            state: Arc::default(),
            sandboxed: false,
        },
        network: weavon_core::PolicyHost::new(FetchHost(Arc::clone(&state)), policy),
    };
    (Context::new(Box::new(host)), state)
}

#[cfg(feature = "format-markdown")]
fn add_fetch_replies(state: &Arc<Mutex<FetchState>>) {
    let mut state = state.lock().unwrap();
    for (url, status, body) in [
        // Crossref moves an old DOI; the redirect stays on a permitted host.
        (
            "https://api.crossref.org/works/10.1000/old",
            301,
            "/works/10.1000/xyz",
        ),
        ("https://api.crossref.org/works/10.1000/xyz", 200, CROSSREF),
        (
            "https://export.arxiv.org/api/query?id_list=2101.00001",
            200,
            ARXIV,
        ),
        (
            "https://api.ncbi.nlm.nih.gov/lit/ctxp/v1/pubmed/?format=csl&id=12345",
            200,
            PUBMED,
        ),
        (
            "https://openlibrary.org/isbn/9780134685991.json",
            200,
            OPEN_LIBRARY,
        ),
        (
            "https://openlibrary.org/authors/OL1A.json",
            200,
            r#"{"name":"Joshua Bloch"}"#,
        ),
        // A redirect to a host outside the policy, and a missing record.
        (
            "https://api.crossref.org/works/10.1000/escape",
            302,
            "https://evil.test/works/10.1000/xyz",
        ),
        ("https://evil.test/works/10.1000/xyz", 200, CROSSREF),
        ("https://api.crossref.org/works/10.1000/gone", 404, "{}"),
    ] {
        state
            .replies
            .insert(url.to_owned(), (status, body.to_owned()));
    }
}

#[cfg(feature = "format-markdown")]
fn resolve_with_fetch(source: &str) -> (Result<CitationResolveStats>, Context, Pandoc) {
    let (mut context, state) = fetch_mock();
    add_fetch_replies(&state);
    let mut doc = markdown(source, &mut context);
    let result = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Update),
        &mut context,
    );
    (result, context, doc)
}

#[cfg(feature = "format-markdown")]
#[test]
fn update_mode_resolves_each_scheme_through_host_fetch() {
    let (mut context, state) = fetch_mock();
    add_fetch_replies(&state);
    let mut doc = markdown(
        "[@doi:10.1000/old; @arxiv:2101.00001; @pmid:12345; @isbn:978-0-13-468599-1]",
        &mut context,
    );
    let stats = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Update),
        &mut context,
    );
    let stats = match stats {
        Ok(stats) => stats,
        Err(error) => panic!("{error}: {:?}", context.diagnostics()),
    };
    assert_eq!((stats.keys, stats.fetched, stats.injected), (4, 4, 4));
    let requests = state.lock().unwrap().requests.clone();
    let csl = "application/vnd.citationstyles.csl+json, application/json;q=0.9";
    // The resolver fetches the missing keys in the order of their lockfile keys.
    let expected = [
        (
            "https://export.arxiv.org/api/query?id_list=2101.00001",
            "application/atom+xml",
        ),
        ("https://api.crossref.org/works/10.1000/old", csl),
        ("https://api.crossref.org/works/10.1000/xyz", csl),
        (
            "https://openlibrary.org/isbn/9780134685991.json",
            "application/json",
        ),
        (
            "https://openlibrary.org/authors/OL1A.json",
            "application/json",
        ),
        (
            "https://api.ncbi.nlm.nih.gov/lit/ctxp/v1/pubmed/?format=csl&id=12345",
            "application/json",
        ),
    ];
    let got: Vec<(&str, &str)> = requests
        .iter()
        .map(|(url, accept, _)| (url.as_str(), accept.as_str()))
        .collect();
    assert_eq!(got, expected);
    // The policy host follows each redirect itself: each hop is one request.
    assert!(requests.iter().all(|&(_, _, redirects)| redirects == 0));
    let Some(MetaValue::MetaList(references)) = doc.meta.get("references") else {
        panic!("{:?}", doc.meta);
    };
    let titles: Vec<String> = references
        .iter()
        .filter_map(|item| match item {
            MetaValue::MetaMap(map) => map
                .get("title")
                .map(|v| weavon_core::shared::stringify_meta(v).into_string()),
            _ => None,
        })
        .collect();
    assert_eq!(
        titles,
        [
            "Deep results",
            "Attention & Things: A Survey",
            "Cells",
            "The Book: Second Part"
        ]
    );
}

#[cfg(feature = "format-markdown")]
#[test]
fn a_redirect_outside_the_policy_stops_the_update() {
    let (result, context, _) = resolve_with_fetch("[@doi:10.1000/escape]");
    let error = result.unwrap_err().to_string();
    assert!(error.contains("doi:10.1000/escape"), "{error}");
    assert!(error.contains("evil.test"), "{error}");
    assert_eq!(context.diagnostics()[0].code, "E_CITATION_FETCH");
}

#[cfg(feature = "format-markdown")]
#[test]
fn an_error_status_and_an_offline_host_give_clean_errors() {
    let (result, context, _) = resolve_with_fetch("[@doi:10.1000/gone]");
    let error = result.unwrap_err().to_string();
    assert!(error.contains("HTTP status 404"), "{error}");
    assert_eq!(context.diagnostics()[0].code, "E_CITATION_FETCH");
    for source in [
        "[@arxiv:2101.99999]",
        "[@pmid:999]",
        "[@isbn:9780000000002]",
    ] {
        let (result, context, _) = resolve_with_fetch(source);
        let error = result.unwrap_err().to_string();
        assert!(error.contains("could not resolve the host"), "{error}");
        assert_eq!(context.diagnostics()[0].code, "E_CITATION_FETCH");
    }
}

#[cfg(feature = "format-markdown")]
fn many_authors(count: usize) -> Vec<(String, String)> {
    (1..=count)
        .map(|n| (format!("Author{n}"), format!("Given{n}")))
        .collect()
}

#[cfg(feature = "format-markdown")]
fn reference_authors(doc: &Pandoc) -> Vec<String> {
    let Some(MetaValue::MetaList(references)) = doc.meta.get("references") else {
        panic!("{:?}", doc.meta);
    };
    let Some(MetaValue::MetaMap(reference)) = references.first() else {
        panic!("{references:?}");
    };
    let Some(MetaValue::MetaList(authors)) = reference.get("author") else {
        panic!("{reference:?}");
    };
    authors
        .iter()
        .filter_map(|author| match author {
            MetaValue::MetaMap(name) => name
                .get("family")
                .map(|v| weavon_core::shared::stringify_meta(v).into_string()),
            _ => None,
        })
        .collect()
}

#[cfg(feature = "format-markdown")]
#[test]
fn every_author_of_a_large_collaboration_is_kept() {
    let authors = many_authors(150);
    let names: Vec<String> = authors
        .iter()
        .map(|(family, given)| format!(r#"{{"family":"{family}","given":"{given}"}}"#))
        .collect();
    let reply = format!(
        r#"{{"message":{{"type":"journal-article","title":["Big science"],"author":[{}]}}}}"#,
        names.join(",")
    );
    let (mut context, state) = mock(false);
    state.lock().unwrap().replies.insert(
        "https://api.crossref.org/works/10.1000/many".to_owned(),
        reply,
    );
    let mut doc = markdown("[@doi:10.1000/many]", &mut context);
    resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Update),
        &mut context,
    )
    .unwrap();
    let written = state.lock().unwrap().files["refs.lock.json"].clone();
    let written = String::from_utf8(written).unwrap();
    let lockfile = CitationLockfile::from_json(&written).unwrap();
    assert_eq!(lockfile.entries["doi:10.1000/many"].authors, authors);
    assert_eq!(lockfile.to_json(), written);
    assert_eq!(reference_authors(&doc).last().unwrap(), "Author150");

    let (mut context, state) = mock(false);
    state
        .lock()
        .unwrap()
        .files
        .insert("refs.lock.json".to_owned(), written.into_bytes());
    let mut doc = markdown("[@doi:10.1000/many]", &mut context);
    resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Lockfile),
        &mut context,
    )
    .unwrap();
    let families = reference_authors(&doc);
    assert_eq!(families.len(), 150);
    assert_eq!(families.last().unwrap(), "Author150");
}

#[test]
fn an_open_library_record_with_too_many_authors_is_refused() {
    let keys: Vec<String> = (1..=101)
        .map(|n| format!(r#"{{"key":"/authors/OL{n}A"}}"#))
        .collect();
    let edition = format!(r#"{{"title":"Atlas","authors":[{}]}}"#, keys.join(","));
    let (mut context, state) = mock(false);
    let error = parse_open_library("isbn:9780134685991", &edition, &mut context).unwrap_err();
    assert!(error.contains("more than 100 authors"), "{error}");
    assert!(state.lock().unwrap().fetched.is_empty());
}

#[cfg(feature = "format-markdown")]
#[test]
fn a_lockfile_over_the_read_limit_is_not_written() {
    let (mut context, state) = mock(false);
    add_replies(&state);
    let good = CitationLockfile::default().to_json().into_bytes();
    state
        .lock()
        .unwrap()
        .files
        .insert("refs.lock.json".to_owned(), good.clone());
    context.limits.max_input_size = 256;
    let mut doc = markdown("[@doi:10.1000/xyz]", &mut context);
    let error = resolve_document_citations(
        &mut doc,
        &options(ResolveCitationsMode::Update),
        &mut context,
    )
    .unwrap_err();
    assert!(error.to_string().contains("256 bytes"), "{error}");
    assert_eq!(context.diagnostics()[0].code, "E_CITATION_LOCKFILE");
    let state = state.lock().unwrap();
    assert_eq!(state.writes, 0);
    assert_eq!(state.files["refs.lock.json"], good);
}
