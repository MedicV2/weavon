//! Unicode NFC canonical composition without external dependencies.
//!
//! Composes algorithmic Hangul Jamo sequences (LV and LVT per Unicode
//! Standard section 3.12) and BMP canonical combining sequences (Latin,
//! Vietnamese, Greek, Cyrillic, Arabic, Hebrew, and Kana) so decomposed
//! NFD text from macOS and other tools maps to precomposed glyphs.

mod ccc_table;
mod composition_table;

use std::borrow::Cow;
use std::ops::Range;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::SortCold as _;

use ccc_table::CCC_RANGES;
use composition_table::COMP;

const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

/// Returns the Unicode Canonical Combining Class of `c` (0 for starters).
pub(crate) fn canonical_combining_class(c: char) -> u8 {
    let cp = u32::from(c);
    if !(0x0300..=0xFFFF).contains(&cp) {
        return 0;
    }
    let cp = cp as u16;
    let idx = CCC_RANGES.partition_point(|&(lo, _, _)| lo <= cp);
    if idx == 0 {
        return 0;
    }
    let (_, hi, ccc) = CCC_RANGES[idx - 1];
    if cp <= hi { ccc } else { 0 }
}

/// Composes two characters if they form a primary canonical pair or a
/// Hangul syllable.
fn compose_pair(a: char, b: char) -> Option<char> {
    let au = u32::from(a);
    let bu = u32::from(b);
    if (L_BASE..L_BASE + L_COUNT).contains(&au) && (V_BASE..V_BASE + V_COUNT).contains(&bu) {
        let s = S_BASE + (au - L_BASE) * N_COUNT + (bu - V_BASE) * T_COUNT;
        return char::from_u32(s);
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&au)
        && (au - S_BASE).is_multiple_of(T_COUNT)
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&bu)
    {
        return char::from_u32(au + (bu - T_BASE));
    }
    let a16 = u16::try_from(au).ok()?;
    let b16 = u16::try_from(bu).ok()?;
    COMP.binary_search_by_key(&(a16, b16), |&(x, y, _)| (x, y))
        .ok()
        .and_then(|i| char::from_u32(u32::from(COMP.at(i).2)))
}

/// Returns the two-character canonical decomposition of `c` if it exists
/// in the BMP composition table.
fn decompose_bmp(c: char) -> Option<(char, char)> {
    let cp = u16::try_from(u32::from(c)).ok()?;
    if cp < 0x00C0 {
        return None;
    }
    COMP.iter()
        .find(|&&(_, _, r)| r == cp)
        .and_then(|&(a, b, _)| Some((char::from_u32(u32::from(a))?, char::from_u32(u32::from(b))?)))
}

/// Recursively expands `c` into its canonical decomposition (excluding Hangul).
fn push_canonical_decomp(c: char, span: Range<usize>, out: &mut Vec<(Range<usize>, char, u8)>) {
    if let Some((a, b)) = decompose_bmp(c) {
        push_canonical_decomp(a, span.clone(), out);
        push_canonical_decomp(b, span, out);
    } else {
        out.push((span, c, canonical_combining_class(c)));
    }
}

/// Returns `true` when `c` is a `ccc == 0` second character in `COMP`
/// (such as Bengali, Oriya, Tamil, Kannada, Malayalam, Sinhala, Myanmar,
/// and Balinese two-part vowels).
fn is_starter_composition_second(c: char) -> bool {
    matches!(
        u32::from(c),
        0x09BE
            | 0x09D7
            | 0x0B3E
            | 0x0B56
            | 0x0B57
            | 0x0BBE
            | 0x0BD7
            | 0x0CC2
            | 0x0CD5
            | 0x0CD6
            | 0x0D3E
            | 0x0D57
            | 0x0DCF
            | 0x0DDF
            | 0x102E
            | 0x1B35
    )
}

fn needs_nfc_pass(text: &str) -> bool {
    if text.is_ascii() {
        return false;
    }
    text.chars().any(|c| {
        let cp = u32::from(c);
        (0x1100..=0x11FF).contains(&cp)
            || canonical_combining_class(c) > 0
            || is_starter_composition_second(c)
    })
}

/// Normalizes `text` into NFC canonical composition form.
///
/// Returns `Cow::Borrowed` without allocating when `text` is ASCII or
/// contains no combining marks, conjoining Hangul Jamo, or starter
/// composition tails.
pub fn normalize_nfc(text: &str) -> Cow<'_, str> {
    if !needs_nfc_pass(text) {
        return Cow::Borrowed(text);
    }
    let clusters = nfc_clusters(text);
    let mut out = String::with_capacity(text.len());
    for (_, ch) in clusters {
        out.push(ch);
    }
    if out == text {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(out)
    }
}

/// Attaches byte spans of marks composed into `cluster[0]` onto touching
/// surviving spans in `cluster` so the emitted ranges cover the whole source
/// cluster without dropping composed marks or overlapping sibling ranges.
fn flush_composed_spans(cluster: &mut [(Range<usize>, char)], pending: &mut Vec<Range<usize>>) {
    if pending.is_empty() || cluster.is_empty() {
        pending.clear();
        return;
    }
    if pending.len() > 1 {
        pending.sort_cold_by_key(|r| (r.start, r.end));
        let mut write = 0;
        for read in 1..pending.len() {
            if pending[read].start <= pending[write].end {
                let end = pending[read].end;
                pending[write].end = pending[write].end.max(end);
            } else {
                write += 1;
                *pending.at_mut(write) = pending.at(read).clone();
            }
        }
        pending.truncate(write + 1);
    }
    for span in pending.drain(..) {
        if cluster
            .iter()
            .any(|(r, _)| r.start <= span.start && span.end <= r.end)
        {
            continue;
        }
        if let Some((target, _)) = cluster
            .iter_mut()
            .find(|(r, _)| r.start <= span.end && span.start <= r.end)
        {
            target.start = target.start.min(span.start);
            target.end = target.end.max(span.end);
        } else if let Some((target, _)) = cluster.first_mut() {
            target.start = target.start.min(span.start);
            target.end = target.end.max(span.end);
        }
    }
}

/// Returns NFC-composed characters together with their byte ranges in `text`.
pub(crate) fn nfc_clusters(text: &str) -> Vec<(Range<usize>, char)> {
    if !needs_nfc_pass(text) {
        return text
            .char_indices()
            .map(|(i, c)| (i..i + c.len_utf8(), c))
            .collect();
    }
    let raw: Vec<(Range<usize>, char)> = text
        .char_indices()
        .map(|(i, c)| (i..i + c.len_utf8(), c))
        .collect();
    let mut expanded: Vec<(Range<usize>, char, u8)> = Vec::with_capacity(raw.len());
    for (idx, (span, ch)) in raw.iter().enumerate() {
        let ccc = canonical_combining_class(*ch);
        let next_comb = raw
            .get(idx + 1)
            .is_some_and(|(_, nc)| canonical_combining_class(*nc) > 0);
        if ccc == 0 && next_comb && u32::from(*ch) >= 0x00C0 {
            push_canonical_decomp(*ch, span.clone(), &mut expanded);
        } else {
            expanded.push((span.clone(), *ch, ccc));
        }
    }
    // Canonical ordering of combining mark runs (stable sort by CCC).
    let mut pos = 0;
    while pos < expanded.len() {
        if expanded.at(pos).2 == 0 {
            pos += 1;
            continue;
        }
        let start = pos;
        while pos < expanded.len() && expanded.at(pos).2 > 0 {
            pos += 1;
        }
        let marks = expanded.at_mut(start..pos);
        if !marks.is_sorted_by_key(|m| m.2) {
            marks.sort_cold_by_key(|m| m.2);
        }
    }
    // Canonical composition (UAX #15).
    let mut out: Vec<(Range<usize>, char)> = Vec::with_capacity(expanded.len());
    let mut pending: Vec<Range<usize>> = Vec::new();
    let mut starter_idx: Option<usize> = None;
    let mut last_ccc: u8 = 0;
    for (span, ch, ccc) in expanded {
        if let Some(si) = starter_idx
            && (last_ccc < ccc || last_ccc == 0)
            && let Some(composed) = compose_pair(out.at(si).1, ch)
        {
            out[si].1 = composed;
            pending.push(span);
            continue;
        }
        if ccc == 0 {
            if let Some(si) = starter_idx {
                flush_composed_spans(out.at_mut(si..), &mut pending);
            }
            starter_idx = Some(out.len());
            last_ccc = 0;
        } else {
            last_ccc = ccc;
        }
        out.push((span, ch));
    }
    if let Some(si) = starter_idx {
        flush_composed_spans(out.at_mut(si..), &mut pending);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_comp_pair_triggers_fast_path_and_composes() {
        for &(a, b, r) in COMP {
            let Some(ca) = char::from_u32(u32::from(a)) else {
                continue;
            };
            let Some(cb) = char::from_u32(u32::from(b)) else {
                continue;
            };
            let Some(cr) = char::from_u32(u32::from(r)) else {
                continue;
            };
            let mut pair = String::new();
            pair.push(ca);
            pair.push(cb);
            assert!(
                needs_nfc_pass(&pair),
                "fast path skipped COMP pair U+{a:04X} + U+{b:04X}"
            );
            assert_eq!(
                normalize_nfc(&pair).as_ref(),
                cr.to_string(),
                "failed to compose U+{a:04X} + U+{b:04X} -> U+{r:04X}"
            );
        }
    }
}
