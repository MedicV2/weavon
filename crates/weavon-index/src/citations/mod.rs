//! A graph of the citations and cross-references of a corpus.

mod parse;

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use weavon_ast::json::JsonWriter;

use self::parse::{Entry, Word};
use crate::document::{BlockKind, DocumentText, address};
use crate::entity::{EntityKind, extract_entities};
use crate::error::IndexError;
use crate::index::CorpusIndex;
use crate::limits::Interrupt;

const OWN_ID_BLOCKS: usize = 3;
const MIN_TITLE_WORDS: usize = 3;
const MAX_ENTRIES: usize = 10_000;

/// How a citation names the document that it cites.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CitationMatch {
    /// The DOI of the cited document.
    Doi,
    /// The arXiv identifier of the cited document.
    Arxiv,
    /// The title of the cited document.
    Title,
}

impl CitationMatch {
    /// Returns the name: `doi`, `arxiv` or `title`.
    pub fn name(self) -> &'static str {
        match self {
            CitationMatch::Doi => "doi",
            CitationMatch::Arxiv => "arxiv",
            CitationMatch::Title => "title",
        }
    }
}

/// A document of the graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphDocument {
    /// The document path.
    pub path: String,
    /// The title.
    pub title: String,
    /// The DOI that the first blocks give on a line of its own, in lowercase.
    pub doi: Option<String>,
    /// The arXiv identifier that the first blocks give, without a version.
    pub arxiv: Option<String>,
}

/// A place in a document, as `PATH#LOCATOR`, with its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The document path and the block locator.
    pub locator: String,
    /// The byte range in the text of the block.
    pub span: Range<usize>,
    /// The text in that range.
    pub text: String,
}

/// An edge from one document to a document that it cites.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Citation {
    /// The path of the citing document.
    pub from: String,
    /// The path of the cited document.
    pub to: String,
    /// The best match of the edge: a DOI, then an arXiv identifier, then a
    /// title.
    pub by: CitationMatch,
    /// The first reference entry or text that names the cited document.
    pub place: Place,
    /// The markers such as `[3]` and the author and year citations such as
    /// `(Lima et al., 2021)` that point at an entry of this edge. A
    /// document without a reference list has no mentions.
    pub mentions: Vec<Place>,
}

/// A reference such as `Section 4.2` to a heading of the same document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossReference {
    /// The document path.
    pub path: String,
    /// The key, as in `section 4.2`.
    pub key: String,
    /// The reference.
    pub from: Place,
    /// The locator of the heading, as `PATH#LOCATOR`.
    pub to: String,
}

/// What an unresolved reference is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnresolvedKind {
    /// A reference entry that names no document of the corpus.
    Entry,
    /// A marker such as `[9]` without an entry of that number.
    Marker,
    /// An author and year citation that names no single entry.
    AuthorYear,
    /// A cross-reference without a heading of that key.
    CrossReference,
}

impl UnresolvedKind {
    /// Returns the name: `entry`, `marker`, `author-year` or
    /// `cross-reference`.
    pub fn name(self) -> &'static str {
        match self {
            UnresolvedKind::Entry => "entry",
            UnresolvedKind::Marker => "marker",
            UnresolvedKind::AuthorYear => "author-year",
            UnresolvedKind::CrossReference => "cross-reference",
        }
    }
}

/// A reference that the graph could not follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unresolved {
    /// What the reference is.
    pub kind: UnresolvedKind,
    /// The path of the document.
    pub path: String,
    /// The reference.
    pub place: Place,
}

/// The citations between the documents of a corpus and the
/// cross-references inside each document.
///
/// A document cites another document when one of its reference entries or
/// its text gives the DOI, the arXiv identifier or the title of the other
/// document. A DOI or an arXiv identifier that names a document outside
/// the corpus stops a title match to a document that has an identifier of
/// that kind. A title counts when it has three words or more, and in an
/// entry it must stand between marks such as `.` or `"`. When two titles
/// match, the longer one wins.
///
/// ```
/// use weavon_index::{CitationGraph, DocPath, DocumentText, FileStamp, IndexBuilder,
///     IndexConfig, Interrupt, SourceDocument};
///
/// let mut builder = IndexBuilder::new(IndexConfig::default());
/// for (path, title, text) in [
///     ("a.txt", "Sparse Attention for Clinical Notes", "DOI: 10.5555/a.1\n\nAs shown [1].\n\n# References\n\n[1] B. Okafor. Dense Retrieval at Scale. 2020."),
///     ("b.txt", "Dense Retrieval at Scale", "Text."),
/// ] {
///     builder.insert(SourceDocument {
///         path: DocPath::new(path)?,
///         stamp: FileStamp { mtime_secs: 1, mtime_nanos: 0, size: 1 },
///         content_hash: [0; 32],
///         text: DocumentText::from_plain_text("text", title, text),
///     })?;
/// }
/// let index = builder.build(&Interrupt::none())?;
/// let graph = CitationGraph::build(&index, &Interrupt::none())?;
/// assert_eq!(graph.citations[0].to, "b.txt");
/// assert_eq!(graph.citations[0].mentions[0].text, "[1]");
/// assert!(graph.to_dot().contains("\"a.txt\" -> \"b.txt\""));
/// # Ok::<(), weavon_index::IndexError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CitationGraph {
    /// The documents, in the order of the index.
    pub documents: Vec<GraphDocument>,
    /// The citations, in the order of their citing and cited paths.
    pub citations: Vec<Citation>,
    /// The cross-references, in document and block order.
    pub cross_references: Vec<CrossReference>,
    /// The references that the graph could not follow, in document order.
    pub unresolved: Vec<Unresolved>,
}

struct Titles {
    words: Vec<Vec<String>>,
    starts: HashMap<[String; MIN_TITLE_WORDS], Vec<usize>>,
}

impl Titles {
    fn new(documents: &[GraphDocument]) -> Self {
        let mut starts: HashMap<[String; MIN_TITLE_WORDS], Vec<usize>> = HashMap::new();
        let mut words = Vec::new();
        for (index, document) in documents.iter().enumerate() {
            let title: Vec<String> = parse::words(&document.title)
                .into_iter()
                .map(|word| word.folded)
                .collect();
            if let [a, b, c, ..] = title.as_slice() {
                starts
                    .entry([a.clone(), b.clone(), c.clone()])
                    .or_default()
                    .push(index);
            }
            words.push(title);
        }
        Titles { words, starts }
    }

    fn find(&self, text: &str, words: &[Word], marked: bool) -> Vec<(usize, Range<usize>)> {
        let mut out: Vec<(usize, Range<usize>)> = Vec::new();
        let mut at = 0;
        while at + MIN_TITLE_WORDS <= words.len() {
            let key = [
                words[at].folded.clone(),
                words[at + 1].folded.clone(),
                words[at + 2].folded.clone(),
            ];
            let mut best: Option<(usize, usize)> = None;
            let mut tied = false;
            for &document in self.starts.get(&key).into_iter().flatten() {
                let title = &self.words[document];
                let end = at + title.len();
                let fits = end <= words.len()
                    && words[at..end]
                        .iter()
                        .zip(title)
                        .all(|(word, title)| word.folded == *title)
                    && (!marked
                        || stands_alone(text, words[at].span.start, words[end - 1].span.end));
                match best {
                    _ if !fits => {}
                    Some((_, length)) if length > title.len() => {}
                    Some((_, length)) if length == title.len() => tied = true,
                    _ => {
                        best = Some((document, title.len()));
                        tied = false;
                    }
                }
            }
            match best.filter(|_| !tied) {
                Some((document, length)) => {
                    out.push((
                        document,
                        words[at].span.start..words[at + length - 1].span.end,
                    ));
                    at += length;
                }
                None => at += 1,
            }
        }
        out
    }
}

fn stands_alone(text: &str, start: usize, end: usize) -> bool {
    let mark = |c: char| {
        matches!(
            c,
            '.' | ','
                | ';'
                | ':'
                | '"'
                | '\u{201C}'
                | '\u{201D}'
                | '?'
                | '!'
                | '('
                | ')'
                | '['
                | ']'
                | '_'
                | '*'
        )
    };
    let before = text[..start].trim_end_matches(' ').chars().next_back();
    let after = text[end..].trim_start_matches(' ').chars().next();
    before.is_none_or(mark) && after.is_none_or(mark)
}

struct Edge {
    by: CitationMatch,
    place: Place,
    mentions: Vec<Place>,
}

impl CitationGraph {
    /// Builds the graph of the documents of `index`.
    ///
    /// # Errors
    ///
    /// [`IndexError::Cancelled`] or [`IndexError::Timeout`] from `interrupt`.
    pub fn build(index: &CorpusIndex, interrupt: &Interrupt) -> Result<Self, IndexError> {
        let mut texts = Vec::with_capacity(index.len());
        let mut documents = Vec::with_capacity(index.len());
        for info in index.documents() {
            interrupt.check()?;
            let text = info.text();
            let (doi, arxiv) = own_ids(&text);
            documents.push(GraphDocument {
                path: info.path().to_owned(),
                title: text.title.clone(),
                doi,
                arxiv,
            });
            texts.push(text);
        }
        let titles = Titles::new(&documents);
        let dois = unique(documents.iter().map(|document| document.doi.clone()));
        let arxiv = unique(documents.iter().map(|document| document.arxiv.clone()));
        let mut graph = CitationGraph {
            documents,
            ..CitationGraph::default()
        };
        let mut edges: BTreeMap<(usize, usize), Edge> = BTreeMap::new();
        for (from, text) in texts.iter().enumerate() {
            interrupt.check()?;
            let reader = Reader {
                graph: &graph,
                from,
                text,
                titles: &titles,
                dois: &dois,
                arxiv: &arxiv,
            };
            let found = reader.read(interrupt)?;
            for (to, by, place, mentions) in found.citations {
                let edge = edges.entry((from, to)).or_insert_with(|| Edge {
                    by,
                    place: place.clone(),
                    mentions: Vec::new(),
                });
                if by < edge.by {
                    edge.by = by;
                    edge.place = place;
                }
                edge.mentions.extend(mentions);
            }
            graph.cross_references.extend(found.cross_references);
            graph.unresolved.extend(found.unresolved);
        }
        for ((from, to), mut edge) in edges {
            edge.mentions
                .sort_by(|a, b| (&a.locator, a.span.start).cmp(&(&b.locator, b.span.start)));
            edge.mentions.dedup();
            graph.citations.push(Citation {
                from: graph.documents[from].path.clone(),
                to: graph.documents[to].path.clone(),
                by: edge.by,
                place: edge.place,
                mentions: edge.mentions,
            });
        }
        graph
            .citations
            .sort_by(|a, b| (&a.from, &a.to).cmp(&(&b.from, &b.to)));
        Ok(graph)
    }

    /// Writes the graph as one line of JSON with the keys `schema`
    /// (`weavon.citations`), `schema_version`, `documents`, `citations`,
    /// `cross_references` and `unresolved`. A document with no DOI or no
    /// arXiv identifier has no `doi` or `arxiv` key. The same graph gives
    /// the same bytes.
    pub fn to_json(&self) -> String {
        let mut out = JsonWriter::new();
        out.object(|out| {
            out.field_str("schema", "weavon.citations")
                .field_str("schema_version", "1.0");
            out.field("documents", |out| {
                out.array(|out| {
                    for document in &self.documents {
                        out.item(|out| {
                            out.object(|out| {
                                out.field_str("path", &document.path);
                                out.field_str("title", &document.title);
                                if let Some(doi) = &document.doi {
                                    out.field_str("doi", doi);
                                }
                                if let Some(arxiv) = &document.arxiv {
                                    out.field_str("arxiv", arxiv);
                                }
                            });
                        });
                    }
                });
            });
            out.field("citations", |out| {
                out.array(|out| {
                    for citation in &self.citations {
                        out.item(|out| {
                            out.object(|out| {
                                out.field_str("from", &citation.from);
                                out.field_str("to", &citation.to);
                                out.field_str("by", citation.by.name());
                                out.field("place", |out| write_place(out, &citation.place));
                                out.field("mentions", |out| {
                                    out.array(|out| {
                                        for mention in &citation.mentions {
                                            out.item(|out| write_place(out, mention));
                                        }
                                    });
                                });
                            });
                        });
                    }
                });
            });
            out.field("cross_references", |out| {
                out.array(|out| {
                    for reference in &self.cross_references {
                        out.item(|out| {
                            out.object(|out| {
                                out.field_str("path", &reference.path);
                                out.field_str("key", &reference.key);
                                out.field("from", |out| write_place(out, &reference.from));
                                out.field_str("to", &reference.to);
                            });
                        });
                    }
                });
            });
            out.field("unresolved", |out| {
                out.array(|out| {
                    for unresolved in &self.unresolved {
                        out.item(|out| {
                            out.object(|out| {
                                out.field_str("kind", unresolved.kind.name());
                                out.field_str("path", &unresolved.path);
                                out.field("place", |out| write_place(out, &unresolved.place));
                            });
                        });
                    }
                });
            });
        });
        out.into_string()
    }

    /// Writes the graph in the Graphviz DOT language. Each document is a
    /// node with its title as the label, and each citation is an edge with
    /// its match as the label. The cross-references of a document are
    /// edges between block nodes in a cluster of that document.
    pub fn to_dot(&self) -> String {
        let mut out = String::from("digraph citations {\n  rankdir=LR;\n  node [shape=box];\n");
        for document in &self.documents {
            out.push_str(&format!(
                "  {} [label={}];\n",
                dot_id(&document.path),
                dot_id(&document.title)
            ));
        }
        for citation in &self.citations {
            out.push_str(&format!(
                "  {} -> {} [label={}];\n",
                dot_id(&citation.from),
                dot_id(&citation.to),
                dot_id(citation.by.name())
            ));
        }
        let mut by_path: BTreeMap<&str, Vec<&CrossReference>> = BTreeMap::new();
        for reference in &self.cross_references {
            by_path.entry(&reference.path).or_default().push(reference);
        }
        for (cluster, (path, references)) in by_path.into_iter().enumerate() {
            out.push_str(&format!(
                "  subgraph {} {{\n    label={};\n",
                dot_id(&format!("cluster_{cluster}")),
                dot_id(path)
            ));
            for reference in references {
                out.push_str(&format!(
                    "    {} -> {} [label={}];\n",
                    dot_id(&reference.from.locator),
                    dot_id(&reference.to),
                    dot_id(&reference.key)
                ));
            }
            out.push_str("  }\n");
        }
        out.push_str("}\n");
        out
    }
}

fn write_place(out: &mut JsonWriter, place: &Place) {
    out.object(|out| {
        out.field_str("locator", &place.locator);
        out.field("span", |out| {
            out.array(|out| {
                out.item(|out| {
                    out.usize(place.span.start);
                });
                out.item(|out| {
                    out.usize(place.span.end);
                });
            });
        });
        out.field_str("text", &place.text);
    });
}

fn dot_id(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn unique(keys: impl Iterator<Item = Option<String>>) -> HashMap<String, usize> {
    let mut found: HashMap<String, Option<usize>> = HashMap::new();
    for (index, key) in keys.enumerate() {
        if let Some(key) = key {
            found
                .entry(key)
                .and_modify(|slot| *slot = None)
                .or_insert(Some(index));
        }
    }
    found
        .into_iter()
        .filter_map(|(key, index)| index.map(|index| (key, index)))
        .collect()
}

fn own_ids(text: &DocumentText) -> (Option<String>, Option<String>) {
    let mut doi = None;
    let mut arxiv = None;
    let front = text
        .blocks
        .iter()
        .skip_while(|block| block.text == text.title);
    for block in front.take(OWN_ID_BLOCKS) {
        for line in block.text.lines() {
            let lower = line.trim_start().to_ascii_lowercase();
            if lower.starts_with("doi") || lower.starts_with("https://doi.org/") {
                doi = doi.or_else(|| parse::dois(line).into_iter().next().map(|found| found.1));
            }
            if lower.starts_with("arxiv") || lower.starts_with("https://arxiv.org/") {
                arxiv = arxiv.or_else(|| {
                    parse::arxiv_ids(line)
                        .into_iter()
                        .next()
                        .map(|found| found.1)
                });
            }
        }
    }
    (doi, arxiv)
}

type Found = (usize, CitationMatch, Place, Vec<Place>);

enum Target {
    Document(usize, CitationMatch),
    Itself,
    Outside,
}

#[derive(Default)]
struct Findings {
    citations: Vec<Found>,
    cross_references: Vec<CrossReference>,
    unresolved: Vec<Unresolved>,
}

struct Reader<'a> {
    graph: &'a CitationGraph,
    from: usize,
    text: &'a DocumentText,
    titles: &'a Titles,
    dois: &'a HashMap<String, usize>,
    arxiv: &'a HashMap<String, usize>,
}

impl Reader<'_> {
    fn place(&self, block: usize, span: Range<usize>) -> Place {
        let block = &self.text.blocks[block];
        Place {
            locator: address(self.path(), block.locator.as_str()),
            text: block.text.get(span.clone()).unwrap_or_default().to_owned(),
            span,
        }
    }

    fn path(&self) -> &str {
        &self.graph.documents[self.from].path
    }

    fn read(&self, interrupt: &Interrupt) -> Result<Findings, IndexError> {
        let mut out = Findings::default();
        let blocks = &self.text.blocks;
        let mut entries: Vec<Entry> = Vec::new();
        let mut in_references = false;
        for (index, block) in blocks.iter().enumerate() {
            if block.kind == BlockKind::Heading {
                in_references = parse::is_reference_heading(&block.text);
            } else if in_references && entries.len() < MAX_ENTRIES {
                parse::entries(index, &block.text, &mut entries);
            }
        }
        let resolved: Vec<Target> = entries
            .iter()
            .map(|entry| self.resolve(&self.text.blocks[entry.block].text[entry.span.clone()]))
            .collect();
        let mut mentions: Vec<Vec<Place>> = entries.iter().map(|_| Vec::new()).collect();
        let mut in_references = false;
        for (index, block) in blocks.iter().enumerate() {
            interrupt.check()?;
            if block.kind == BlockKind::Heading {
                in_references = parse::is_reference_heading(&block.text);
            }
            if in_references {
                continue;
            }
            self.inline_citations(index, &mut out);
            if entries.is_empty() {
                continue;
            }
            for (span, numbers) in parse::markers(&block.text) {
                for number in numbers {
                    match entries
                        .iter()
                        .position(|entry| entry.number == Some(number))
                    {
                        Some(entry) => mentions[entry].push(self.place(index, span.clone())),
                        None => out.unresolved.push(Unresolved {
                            kind: UnresolvedKind::Marker,
                            path: self.path().to_owned(),
                            place: self.place(index, span.clone()),
                        }),
                    }
                }
            }
            for cite in parse::author_years(&block.text) {
                let named: Vec<usize> = (0..entries.len())
                    .filter(|&entry| {
                        let entry = &entries[entry];
                        let text = &blocks[entry.block].text[entry.span.clone()];
                        parse::entry_matches(text, &cite.surname, &cite.year)
                    })
                    .collect();
                match named.as_slice() {
                    [entry] => mentions[*entry].push(self.place(index, cite.span)),
                    _ => out.unresolved.push(Unresolved {
                        kind: UnresolvedKind::AuthorYear,
                        path: self.path().to_owned(),
                        place: self.place(index, cite.span),
                    }),
                }
            }
        }
        for ((entry, found), mentions) in entries.iter().zip(resolved).zip(mentions) {
            let place = self.place(entry.block, entry.span.clone());
            match found {
                Target::Document(to, by) => out.citations.push((to, by, place, mentions)),
                Target::Itself => {}
                Target::Outside => out.unresolved.push(Unresolved {
                    kind: UnresolvedKind::Entry,
                    path: self.path().to_owned(),
                    place,
                }),
            }
        }
        self.cross_references(&mut out);
        Ok(out)
    }

    fn resolve(&self, entry: &str) -> Target {
        let target = |to: usize, by| {
            if to == self.from {
                Target::Itself
            } else {
                Target::Document(to, by)
            }
        };
        let dois = parse::dois(entry);
        if let Some(&to) = dois.iter().find_map(|(_, key)| self.dois.get(key)) {
            return target(to, CitationMatch::Doi);
        }
        let arxiv = parse::arxiv_ids(entry);
        if let Some(&to) = arxiv.iter().find_map(|(_, key)| self.arxiv.get(key)) {
            return target(to, CitationMatch::Arxiv);
        }
        let words = parse::words(entry);
        let found = self.titles.find(entry, &words, true);
        let Some(&(to, _)) = found.first() else {
            return Target::Outside;
        };
        if to == self.from {
            return Target::Itself;
        }
        let other = &self.graph.documents[to];
        let excluded = (!dois.is_empty() && other.doi.is_some())
            || (!arxiv.is_empty() && other.arxiv.is_some());
        if excluded {
            Target::Outside
        } else {
            Target::Document(to, CitationMatch::Title)
        }
    }

    fn inline_citations(&self, index: usize, out: &mut Findings) {
        let block = &self.text.blocks[index];
        let mut found = Vec::new();
        for (span, key) in parse::dois(&block.text) {
            if let Some(&to) = self.dois.get(&key) {
                found.push((to, CitationMatch::Doi, span));
            }
        }
        for (span, key) in parse::arxiv_ids(&block.text) {
            if let Some(&to) = self.arxiv.get(&key) {
                found.push((to, CitationMatch::Arxiv, span));
            }
        }
        let words = parse::words(&block.text);
        for (to, span) in self.titles.find(&block.text, &words, false) {
            found.push((to, CitationMatch::Title, span));
        }
        for (to, by, span) in found {
            if to != self.from {
                out.citations
                    .push((to, by, self.place(index, span), Vec::new()));
            }
        }
    }

    fn cross_references(&self, out: &mut Findings) {
        let blocks = &self.text.blocks;
        let mut headings: HashMap<String, Option<usize>> = HashMap::new();
        let mut name = |key: String, block: usize| {
            headings
                .entry(key)
                .and_modify(|slot| *slot = slot.filter(|&kept| kept == block))
                .or_insert(Some(block));
        };
        for (index, block) in blocks.iter().enumerate() {
            if block.kind == BlockKind::Heading {
                for key in heading_keys(&block.text) {
                    name(key, index);
                }
            }
        }
        for (index, block) in blocks.iter().enumerate() {
            for entity in extract_entities(&block.text) {
                if entity.kind != EntityKind::CrossReference
                    || (block.kind == BlockKind::Heading && entity.span.start == 0)
                {
                    continue;
                }
                let mut key = entity.key.as_str();
                let target = loop {
                    if let Some(found) = headings.get(key) {
                        break *found;
                    }
                    match key.strip_suffix(')').and_then(|rest| rest.rfind('(')) {
                        Some(open) => key = &key[..open],
                        None => break None,
                    }
                };
                let place = self.place(index, entity.span.clone());
                match target {
                    Some(heading) if heading != index => {
                        out.cross_references.push(CrossReference {
                            path: self.path().to_owned(),
                            key: key.to_owned(),
                            from: place,
                            to: address(self.path(), blocks[heading].locator.as_str()),
                        })
                    }
                    Some(_) => {}
                    None => out.unresolved.push(Unresolved {
                        kind: UnresolvedKind::CrossReference,
                        path: self.path().to_owned(),
                        place,
                    }),
                }
            }
        }
    }
}

fn heading_keys(heading: &str) -> Vec<String> {
    let mut keys: Vec<String> = extract_entities(heading)
        .into_iter()
        .filter(|entity| entity.kind == EntityKind::CrossReference && entity.span.start == 0)
        .map(|entity| entity.key)
        .collect();
    let number_end = heading
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(heading.len());
    let number = heading[..number_end].trim_end_matches('.');
    if number.starts_with(|c: char| c.is_ascii_digit()) {
        keys.push(format!("section {number}"));
        keys.push(format!("clause {number}"));
    }
    keys
}
