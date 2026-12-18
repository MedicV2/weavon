use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::ops::Range;

use crate::analyze::{CharClass, char_class};
use crate::document::BlockKind;
use crate::error::IndexError;
use crate::fold::{FoldedText, fold};
use crate::index::{CorpusIndex, TermRow, compare_scores};
use crate::limits::{Interrupt, check_limit};
use crate::segment::SegmentMode;

const SNIPPET_LEAD_CHARS: usize = 60;
const SNIPPET_CHARS: usize = 200;

/// The parameters of BM25F ranking.
///
/// The weighted count of a term in a document is the sum of its count in
/// each field times the weight of the field. The weighted count goes into
/// BM25 with `k1` and `b`, and the length of a document is its number of
/// tokens. Each parameter is a finite number of 0 or more, and `b` is 1 or
/// less. A search with another value returns
/// [`IndexError::InvalidParameter`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bm25Params {
    /// The term count saturation. The default is 1.2.
    pub k1: f32,
    /// The length normalization. The default is 0.75.
    pub b: f32,
    /// The weight of the title field. The default is 3.
    pub title_weight: f32,
    /// The weight of the heading field. The default is 2.
    pub heading_weight: f32,
    /// The weight of the body field. The default is 1.
    pub body_weight: f32,
    /// The score of a document that holds the query as a phrase is
    /// multiplied by `1 + phrase_boost`. The default is 0.5.
    pub phrase_boost: f32,
}

impl Default for Bm25Params {
    fn default() -> Self {
        Bm25Params {
            k1: 1.2,
            b: 0.75,
            title_weight: 3.0,
            heading_weight: 2.0,
            body_weight: 1.0,
            phrase_boost: 0.5,
        }
    }
}

impl Bm25Params {
    fn check(&self) -> Result<(), IndexError> {
        let ranges = [
            ("k1", self.k1, f32::MAX),
            ("b", self.b, 1.0),
            ("title_weight", self.title_weight, f32::MAX),
            ("heading_weight", self.heading_weight, f32::MAX),
            ("body_weight", self.body_weight, f32::MAX),
            ("phrase_boost", self.phrase_boost, f32::MAX),
        ];
        match ranges
            .into_iter()
            .find(|&(_, value, max)| !(0.0..=max).contains(&value))
        {
            Some((name, value, _)) => Err(IndexError::InvalidParameter { name, value }),
            None => Ok(()),
        }
    }

    fn weight(&self, kind: BlockKind) -> f32 {
        match kind {
            BlockKind::Title => self.title_weight,
            BlockKind::Heading => self.heading_weight,
            BlockKind::Body => self.body_weight,
        }
    }
}

/// Which documents a query matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryMode {
    /// Documents with each term of the query.
    All,
    /// Documents with one term of the query or more.
    Any,
}

/// A query of [`CorpusIndex::search`].
#[derive(Debug, Clone, PartialEq)]
pub struct Query<'a> {
    /// The text. It is folded and split like the text of a document.
    pub text: &'a str,
    /// Which documents match.
    pub mode: QueryMode,
    /// The most hits to return.
    pub limit: usize,
    /// The ranking parameters.
    pub params: Bm25Params,
    /// The one field that the terms must be in, or `None` for each field.
    /// A hit then names a block of that field, or the title for
    /// [`BlockKind::Title`].
    pub kind: Option<BlockKind>,
}

impl<'a> Query<'a> {
    /// Returns a query for `text` with [`QueryMode::All`], 10 hits, the
    /// default parameters and each field.
    pub fn new(text: &'a str) -> Self {
        Query {
            text,
            mode: QueryMode::All,
            limit: 10,
            params: Bm25Params::default(),
            kind: None,
        }
    }
}

/// One ranked document.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit<'a> {
    /// The path of the document.
    pub path: &'a str,
    /// The BM25F score, with the phrase boost.
    pub score: f32,
    /// `true` when the document holds the query as a phrase.
    pub phrase: bool,
    /// The locator of the block with the most query terms, or `None` when
    /// only the title matches.
    pub locator: Option<&'a str>,
    /// The field of that block, or [`BlockKind::Title`] for the title.
    pub kind: BlockKind,
    /// The byte range of that block in the source file, when known.
    pub source_span: Option<Range<u64>>,
    /// At most 200 characters of the block, or of the title, from about 60
    /// characters before the first match. It does not start or end inside
    /// a word, unless that word holds the first match.
    pub snippet: String,
    /// The byte ranges of the query terms in the snippet.
    pub highlights: Vec<Range<usize>>,
}

#[derive(Clone, Copy)]
struct Ranked {
    score: f32,
    doc: u32,
}

impl Ord for Ranked {
    fn cmp(&self, other: &Self) -> Ordering {
        compare_scores((other.score, other.doc), (self.score, self.doc))
    }
}

impl PartialOrd for Ranked {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Ranked {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Ranked {}

#[derive(Clone, Copy)]
struct Hit {
    ranked: Ranked,
    phrase: bool,
}

impl Ord for Hit {
    fn cmp(&self, other: &Self) -> Ordering {
        self.ranked.cmp(&other.ranked)
    }
}

impl PartialOrd for Hit {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Hit {
    fn eq(&self, other: &Self) -> bool {
        self.ranked == other.ranked
    }
}

impl Eq for Hit {}

pub(crate) fn search<'a>(
    index: &'a CorpusIndex,
    query: &Query<'_>,
    interrupt: &Interrupt,
) -> Result<Vec<SearchHit<'a>>, IndexError> {
    query.params.check()?;
    let folded = fold(query.text);
    let mut spans = Vec::new();
    index
        .analyzer
        .tokens(&folded, SegmentMode::Query, &mut |_, span| spans.push(span));
    let mut terms: Vec<&str> = spans.iter().map(|span| &folded[span.clone()]).collect();
    terms.sort_unstable();
    terms.dedup();
    let limits = &index.config.limits;
    check_limit(
        "max_query_terms",
        terms.len() as u64,
        u64::from(limits.max_query_terms),
    )?;
    let limit = query.limit.min(limits.max_results as usize);
    if terms.is_empty() || limit == 0 || index.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<_> = terms.iter().map(|term| index.term(term)).collect();
    if query.mode == QueryMode::All && rows.iter().any(Option::is_none) {
        return Ok(Vec::new());
    }
    let (scores, matched) = bm25f(index, &rows, query, interrupt)?;
    let need = match query.mode {
        QueryMode::All => rows.len() as u32,
        QueryMode::Any => 1,
    };
    let mut pending: BinaryHeap<Ranked> = scores
        .iter()
        .zip(&matched)
        .enumerate()
        .filter(|(_, (_, hits))| **hits >= need)
        .map(|(doc, (&score, _))| Ranked {
            score,
            doc: doc as u32,
        })
        .collect();
    let all_terms = rows.len() as u32;
    let phrase = (spans.len() >= 2 && rows.iter().all(Option::is_some)).then(|| canonical(&folded));
    let boost = 1.0 + query.params.phrase_boost;
    let bound = if phrase.is_some() { boost } else { 1.0 };
    let mut top: BinaryHeap<Reverse<Hit>> = BinaryHeap::with_capacity(limit + 1);
    while let Some(next) = pending.pop() {
        let best_case = Ranked {
            score: next.score * bound,
            ..next
        };
        if top.len() == limit && top.peek().is_some_and(|worst| best_case < worst.0.ranked) {
            break;
        }
        interrupt.check()?;
        let holds = matched[next.doc as usize] == all_terms
            && phrase
                .as_deref()
                .is_some_and(|phrase| holds_phrase(index, next.doc, phrase, query.kind));
        let hit = Hit {
            ranked: Ranked {
                score: if holds {
                    next.score * boost
                } else {
                    next.score
                },
                ..next
            },
            phrase: holds,
        };
        top.push(Reverse(hit));
        if top.len() > limit {
            top.pop();
        }
    }
    Ok(top
        .into_sorted_vec()
        .into_iter()
        .map(|Reverse(hit)| make_hit(index, hit.ranked, hit.phrase, &terms, query.kind))
        .collect())
}

fn bm25f(
    index: &CorpusIndex,
    rows: &[Option<&TermRow>],
    query: &Query<'_>,
    interrupt: &Interrupt,
) -> Result<(Vec<f32>, Vec<u32>), IndexError> {
    let params = &query.params;
    let in_query =
        |&(kind, tf): &(BlockKind, u32)| tf > 0 && query.kind.is_none_or(|only| only == kind);
    let docs = &index.tables.docs;
    let count = docs.len() as f64;
    let average = (index.tables.total_tokens as f64 / count).max(1.0);
    let (k1, b) = (f64::from(params.k1), f64::from(params.b));
    let mut scores = vec![0f32; docs.len()];
    let mut matched = vec![0u32; docs.len()];
    for row in rows.iter().flatten() {
        interrupt.check()?;
        let df = f64::from(row.df);
        let idf = (1.0 + (count - df + 0.5) / (df + 0.5)).ln();
        for (doc, tf) in index.postings(row) {
            let fields = tf.fields();
            if !fields.iter().any(in_query) {
                continue;
            }
            let doc = doc as usize;
            matched[doc] += 1;
            let weighted: f64 = fields
                .iter()
                .filter(|field| in_query(field))
                .map(|&(kind, tf)| f64::from(tf) * f64::from(params.weight(kind)))
                .sum();
            if weighted > 0.0 {
                let norm = k1 * (1.0 - b + b * f64::from(docs[doc].tokens) / average);
                scores[doc] += (idf * weighted * (k1 + 1.0) / (weighted + norm)) as f32;
            }
        }
    }
    Ok((scores, matched))
}

fn holds_phrase(index: &CorpusIndex, doc: u32, phrase: &str, kind: Option<BlockKind>) -> bool {
    let tables = &index.tables;
    let title = tables.docs[doc as usize].title.get(&tables.strings);
    let in_field = |field: BlockKind| kind.is_none_or(|only| only == field);
    in_field(BlockKind::Title) && text_holds(title, phrase)
        || index
            .doc_blocks(doc)
            .iter()
            .filter(|block| in_field(block.kind))
            .any(|block| text_holds(block.text.get(&tables.text), phrase))
}

fn text_holds(text: &str, phrase: &str) -> bool {
    if !text.is_ascii() {
        return contains_phrase(&canonical(&fold(text)), phrase);
    }
    phrase.is_ascii() && ascii_holds(text.as_bytes(), phrase.as_bytes())
}

fn ascii_holds(text: &[u8], phrase: &[u8]) -> bool {
    let words = |bytes| {
        <[u8]>::split(bytes, |b: &u8| !b.is_ascii_alphanumeric()).filter(|word| !word.is_empty())
    };
    let wanted: Vec<&[u8]> = words(phrase).collect();
    let Some((first, rest)) = wanted.split_first() else {
        return false;
    };
    let mut text = words(text);
    while let Some(word) = text.next() {
        let mut after = text.clone();
        if word.eq_ignore_ascii_case(first)
            && rest.iter().all(|want| {
                after
                    .next()
                    .is_some_and(|word| word.eq_ignore_ascii_case(want))
            })
        {
            return true;
        }
    }
    false
}

fn canonical(folded: &str) -> String {
    let mut out = String::with_capacity(folded.len());
    let mut gap = false;
    for c in folded.chars() {
        if char_class(c) == CharClass::Gap {
            gap = !out.is_empty();
            continue;
        }
        if gap {
            out.push(' ');
            gap = false;
        }
        out.push(c);
    }
    out
}

fn contains_phrase(text: &str, phrase: &str) -> bool {
    let joins = |outside: Option<char>, inside: Option<char>| match (outside, inside) {
        (Some(outside), Some(inside)) => {
            outside != ' '
                && char_class(outside) != CharClass::Cjk
                && char_class(inside) != CharClass::Cjk
        }
        _ => false,
    };
    let (Some(first), Some(last)) = (phrase.chars().next(), phrase.chars().next_back()) else {
        return false;
    };
    let mut from = 0;
    while let Some(found) = text[from..].find(phrase) {
        let at = from + found;
        let before = text[..at].chars().next_back();
        let after = text[at + phrase.len()..].chars().next();
        if !joins(before, Some(first)) && !joins(after, Some(last)) {
            return true;
        }
        from = at + first.len_utf8();
    }
    false
}

fn make_hit<'a>(
    index: &'a CorpusIndex,
    hit: Ranked,
    phrase: bool,
    terms: &[&str],
    kind: Option<BlockKind>,
) -> SearchHit<'a> {
    let tables = &index.tables;
    let doc = &tables.docs[hit.doc as usize];
    let mut best: Option<(usize, usize, Vec<Range<usize>>)> = None;
    for (position, block) in index.doc_blocks(hit.doc).iter().enumerate() {
        if kind.is_some_and(|only| only != block.kind) {
            continue;
        }
        let text = block.text.get(&tables.text);
        if !may_hold_a_term(text, terms) {
            continue;
        }
        let (found, ranges) = matches(index, text, terms);
        if found > best.as_ref().map_or(0, |best| best.1) {
            best = Some((position, found, ranges));
        }
    }
    let path = doc.path.as_str();
    let Some((position, _, ranges)) = best else {
        let title = doc.title.get(&tables.strings);
        let (snippet, highlights) = snippet(title, &matches(index, title, terms).1);
        return SearchHit {
            path,
            score: hit.score,
            phrase,
            locator: None,
            kind: BlockKind::Title,
            source_span: None,
            snippet,
            highlights,
        };
    };
    let block = &index.doc_blocks(hit.doc)[position];
    let (snippet, highlights) = snippet(block.text.get(&tables.text), &ranges);
    SearchHit {
        path,
        score: hit.score,
        phrase,
        locator: Some(block.locator.get(&tables.strings)),
        kind: block.kind,
        source_span: block.source_span.clone(),
        snippet,
        highlights,
    }
}

fn matches(index: &CorpusIndex, raw: &str, terms: &[&str]) -> (usize, Vec<Range<usize>>) {
    let folded = FoldedText::new(raw);
    let mut seen = vec![false; terms.len()];
    let mut ranges: Vec<Range<usize>> = Vec::new();
    index
        .analyzer
        .tokens(&folded.text, SegmentMode::Index, &mut |token, span| {
            if let Ok(found) = terms.binary_search(&token) {
                seen[found] = true;
                ranges.push(folded.raw_offset(span.start)..folded.raw_offset(span.end));
            }
        });
    ranges.sort_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    (seen.iter().filter(|&&seen| seen).count(), merged)
}

fn may_hold_a_term(text: &str, terms: &[&str]) -> bool {
    !text.is_ascii()
        || terms.iter().any(|term| {
            term.is_ascii()
                && text
                    .as_bytes()
                    .windows(term.len())
                    .any(|window| window.eq_ignore_ascii_case(term.as_bytes()))
        })
}

fn snippet(text: &str, ranges: &[Range<usize>]) -> (String, Vec<Range<usize>>) {
    let first = ranges.first().map_or(0, |range| range.start);
    let lead: Vec<usize> = text[..first].char_indices().map(|(at, _)| at).collect();
    let start = lead
        .len()
        .checked_sub(SNIPPET_LEAD_CHARS)
        .map_or(0, |at| lead[at]);
    let end = text[start..]
        .char_indices()
        .nth(SNIPPET_CHARS)
        .map_or(text.len(), |(at, _)| start + at);
    let start = word_start(text, start, first);
    let keep = ranges.first().map_or(start, |range| range.end.min(end));
    let end = word_end(text, start, end, keep);
    let highlights = ranges
        .iter()
        .filter(|range| range.start >= start && range.end <= end)
        .map(|range| range.start - start..range.end - start)
        .collect();
    (text[start..end].to_owned(), highlights)
}

fn word_start(text: &str, start: usize, first: usize) -> usize {
    let lead = &text[start..first];
    let skip = if cuts_a_word(text, start) {
        lead.find(|c| !in_word(c)).unwrap_or(lead.len())
    } else {
        0
    };
    let rest = &lead[skip..];
    first - rest.trim_start().len()
}

fn word_end(text: &str, start: usize, end: usize, keep: usize) -> usize {
    let whole = if cuts_a_word(text, end) {
        text[start..end]
            .rfind(|c| !in_word(c))
            .map_or(end, |gap| start + gap)
    } else {
        end
    };
    let end_at = start + text[start..whole].trim_end().len();
    if end_at < keep { end } else { end_at }
}

fn cuts_a_word(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_some_and(in_word)
        && text[at..].chars().next().is_some_and(in_word)
}

fn in_word(c: char) -> bool {
    matches!(char_class(c), CharClass::Word | CharClass::Mark)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ascii_path_agrees_with_the_folded_path() {
        let texts = [
            "Red apple",
            "the red  apple.",
            "red-apple",
            "redapple",
            "red apples",
            "a red apple",
            "bred apple",
            "RED, APPLE!",
            "red\napple and red apple",
            "",
            "red",
            " red apple ",
            "x red apple2",
            "ba a a",
            "b a a a",
            "aa a",
        ];
        for phrase in ["red apple", "red", "apple", "a red", "1 2", "a a"] {
            for text in texts {
                assert_eq!(
                    ascii_holds(text.as_bytes(), phrase.as_bytes()),
                    contains_phrase(&canonical(&fold(text)), phrase),
                    "{phrase:?} in {text:?}"
                );
            }
        }
    }

    #[test]
    fn ascii_text_folds_to_its_lowercase_form() {
        let ascii: String = (0u8..128).map(char::from).collect();
        assert_eq!(fold(&ascii), ascii.to_ascii_lowercase());
        assert!(may_hold_a_term("Payment TERMS", &["terms"]));
        assert!(!may_hold_a_term("Payment terms", &["fees"]));
        assert!(may_hold_a_term("Zahlungsbedingungen \u{fc}", &["fees"]));
    }
}
