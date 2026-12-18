//! Matches the custom terms and glob patterns of the redaction options.

use std::collections::VecDeque;
use weavon_ast::slicing::EditExt as _;
use weavon_core::shared::IntoText;

use crate::shared::{nfc, nfc_with_spans};
use crate::{Error, Result};

use super::pii::record;

// Scan the reversed trie to get the longest term at each start in one pass.
// A state needs only its longest output, even if many terms share a suffix.
#[derive(Default)]
struct State {
    edges: Vec<(u8, usize)>,
    failure: usize,
    longest: usize,
}

pub(super) struct Terms {
    nodes: Vec<State>,
    insensitive: bool,
}

impl Terms {
    pub(super) fn new(terms: &[String], insensitive: bool) -> Self {
        let mut trie = Self {
            nodes: vec![State::default()],
            insensitive,
        };
        for term in terms {
            let normalized = nfc(term);
            let folded;
            let term = if insensitive {
                folded = normalized.chars().map(lowercase).collect::<String>();
                &folded
            } else {
                normalized.as_ref()
            };
            let mut node = 0;
            for byte in term.bytes().rev() {
                let search = trie
                    .nodes
                    .get(node)
                    .map(|n| n.edges.binary_search_by_key(&byte, |&(b, _)| b));
                node = match search {
                    Some(Ok(i)) => trie
                        .nodes
                        .get(node)
                        .and_then(|n| n.edges.get(i))
                        .map_or(0, |e| e.1),
                    Some(Err(i)) => {
                        let next = trie.nodes.len();
                        trie.nodes.push(State::default());
                        if let Some(st) = trie.nodes.get_mut(node) {
                            st.edges.insert_at(i, (byte, next));
                        }
                        next
                    }
                    None => 0,
                };
            }
            let len = term.len();
            if let Some(st) = trie.nodes.get_mut(node) {
                st.longest = len;
            }
        }
        let mut queue = trie
            .nodes
            .first()
            .map(|n| n.edges.iter().map(|&(_, id)| id).collect::<VecDeque<_>>())
            .unwrap_or_default();
        while let Some(node) = queue.pop_front() {
            let (failure, edge_count) = trie
                .nodes
                .get(node)
                .map_or((0, 0), |n| (n.failure, n.edges.len()));
            for index in 0..edge_count {
                let Some(&(ch, next)) = trie.nodes.get(node).and_then(|n| n.edges.get(index))
                else {
                    continue;
                };
                let fail = trie.advance(failure, ch);
                let fail_longest = trie.nodes.get(fail).map_or(0, |n| n.longest);
                if let Some(st) = trie.nodes.get_mut(next) {
                    st.failure = fail;
                    st.longest = st.longest.max(fail_longest);
                }
                queue.push_back(next);
            }
        }
        trie
    }

    fn edge(&self, node: usize, ch: u8) -> Option<usize> {
        let edges = &self.nodes.get(node)?.edges;
        let i = edges.binary_search_by_key(&ch, |&(ch, _)| ch).ok()?;
        edges.get(i).map(|e| e.1)
    }

    fn advance(&self, mut node: usize, ch: u8) -> usize {
        loop {
            if let Some(next) = self.edge(node, ch) {
                return next;
            }
            if node == 0 {
                return 0;
            }
            node = self.nodes.get(node).map_or(0, |n| n.failure);
        }
    }

    pub(super) fn matches(&self, text: &str, longest: &mut Vec<usize>) {
        if self.nodes.len() == 1 {
            return;
        }
        if let Some((normalized, spans)) = nfc_with_spans(text) {
            let mut nfc_longest = Vec::new();
            self.matches_normalized(&normalized, &mut nfc_longest);
            for (nfc_start, &slot) in nfc_longest.iter().enumerate() {
                let nfc_end = slot >> 1;
                if nfc_end > nfc_start {
                    let orig_start = spans.source_start(nfc_start);
                    let orig_end = spans.source_end(nfc_end);
                    record(longest, text.len(), orig_start, orig_end, false);
                }
            }
            return;
        }
        self.matches_normalized(text, longest);
    }

    fn matches_normalized(&self, text: &str, longest: &mut Vec<usize>) {
        let mut state = 0;
        if !self.insensitive {
            for (start, byte) in text.bytes().enumerate().rev() {
                state = self.advance(state, byte);
                let len = self.nodes.get(state).map_or(0, |n| n.longest);
                record(longest, text.len(), start, start + len, false);
            }
            return;
        }
        let mut ends = Vec::new();
        for (start, ch) in text.char_indices().rev() {
            let mut buffer = [0; 4];
            let folded = lowercase(ch).encode_utf8(&mut buffer);
            for byte in folded.bytes().rev() {
                state = self.advance(state, byte);
                ends.push(start + ch.len_utf8());
            }
            let len = self.nodes.get(state).map_or(0, |n| n.longest);
            if len != 0
                && let Some(&end) = ends.get(ends.len().wrapping_sub(len))
            {
                record(longest, text.len(), start, end, false);
            }
        }
    }
}

fn lowercase(ch: char) -> char {
    let mut lower = ch.to_lowercase();
    let first = lower.next().unwrap_or(ch);
    if lower.next().is_none() { first } else { ch }
}

pub(super) enum Atom {
    Star,
    Any,
    Digit,
    Word,
    Literal(char),
    Class(Vec<(char, char)>),
}

pub(super) fn pattern(pattern: &str) -> Result<Vec<Atom>> {
    let invalid = || Error::Option("Invalid redaction pattern.".into_text());
    let mut chars = pattern.chars().peekable();
    let mut atoms = Vec::new();
    while let Some(ch) = chars.next() {
        atoms.push(match ch {
            '*' => Atom::Star,
            '?' => Atom::Any,
            '\\' => match chars.next().ok_or_else(invalid)? {
                'd' => Atom::Digit,
                'w' => Atom::Word,
                ch => Atom::Literal(ch),
            },
            '[' => {
                let mut ranges = Vec::new();
                while chars.peek().is_some_and(|&ch| ch != ']') {
                    let start = chars.next().ok_or_else(invalid)?;
                    let mut end = start;
                    if chars.peek() == Some(&'-') {
                        chars.next();
                        end = chars
                            .next()
                            .filter(|&ch| ch != ']' && ch >= start)
                            .ok_or_else(invalid)?;
                    }
                    ranges.push((start, end));
                }
                if chars.next() != Some(']') || ranges.is_empty() {
                    return Err(invalid());
                }
                Atom::Class(ranges)
            }
            ch => Atom::Literal(ch),
        });
    }
    if atoms.is_empty() {
        return Err(invalid());
    }
    Ok(atoms)
}

pub(super) fn glob_matches(atoms: &[Atom], text: &str, longest: &mut Vec<usize>) {
    // Each entry is the farthest end for the suffix of the pattern at that
    // position. Visit right to left so a star can also use the next entry.
    let mut ends = (0..=text.len()).map(|i| i + 1).collect::<Vec<_>>();
    for atom in atoms.iter().rev() {
        let Some(last_slot) = ends.last_mut() else {
            continue;
        };
        let mut after = *last_slot;
        if !matches!(atom, Atom::Star) {
            *last_slot = 0;
        }
        let mut current = *last_slot;
        for (start, ch) in text.char_indices().rev() {
            let Some(slot) = ends.get_mut(start) else {
                continue;
            };
            let skip = *slot;
            let matches = match atom {
                Atom::Star => {
                    current = current.max(skip);
                    *slot = current;
                    continue;
                }
                Atom::Any => true,
                Atom::Digit => ch.is_ascii_digit(),
                Atom::Word => ch.is_ascii_alphanumeric() || ch == '_',
                Atom::Literal(want) => ch == *want,
                Atom::Class(ranges) => ranges.iter().any(|&(low, high)| (low..=high).contains(&ch)),
            };
            *slot = if matches { after } else { 0 };
            after = skip;
        }
    }
    for (start, _) in text.char_indices() {
        record(
            longest,
            text.len(),
            start,
            ends.get(start).copied().unwrap_or(0).saturating_sub(1),
            true,
        );
    }
}
