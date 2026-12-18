use super::*;
use weavon_ast::slicing::SliceExt as _;

pub(super) fn is_combining_mark(c: char) -> bool {
    matches!(
        c,
        '\u{0300}'..='\u{036F}'
            | '\u{0591}'..='\u{05BD}'
            | '\u{05BF}'
            | '\u{05C1}'..='\u{05C2}'
            | '\u{05C4}'..='\u{05C5}'
            | '\u{05C7}'
            | '\u{0610}'..='\u{061A}'
            | '\u{064B}'..='\u{065F}'
            | '\u{0670}'
            | '\u{06D6}'..='\u{06DC}'
            | '\u{06DF}'..='\u{06E4}'
            | '\u{06E7}'..='\u{06E8}'
            | '\u{06EA}'..='\u{06ED}'
    )
}

/// Returns `true` when a BCP 47 language tag names a right-to-left language.
pub(crate) fn is_rtl_lang(lang: &str) -> bool {
    let primary = lang
        .trim()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    weavon_ast::is_name!(
        primary.as_str(),
        "ar" | "he"
            | "iw"
            | "fa"
            | "ur"
            | "yi"
            | "ji"
            | "ps"
            | "sd"
            | "ug"
            | "dv"
            | "syr"
            | "ckb"
            | "azb"
            | "pnb"
    )
}

pub(crate) fn is_strong_rtl(c: char) -> bool {
    if is_combining_mark(c)
        || matches!(
            c,
            '\u{0660}'..='\u{0669}' | '\u{066B}' | '\u{066C}' | '\u{06F0}'..='\u{06F9}'
        )
    {
        return false;
    }
    matches!(
        c,
        '\u{0590}'..='\u{05FF}'
            | '\u{0600}'..='\u{06FF}'
            | '\u{0700}'..='\u{074F}'
            | '\u{0750}'..='\u{077F}'
            | '\u{0780}'..='\u{07BF}'
            | '\u{07C0}'..='\u{07FF}'
            | '\u{0800}'..='\u{085F}'
            | '\u{08A0}'..='\u{08FF}'
            | '\u{FB1D}'..='\u{FDFF}'
            | '\u{FE70}'..='\u{FEFF}'
    )
}

pub(crate) fn is_digit_char(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, '\u{0660}'..='\u{0669}' | '\u{06F0}'..='\u{06F9}')
}

pub(crate) fn is_strong_ltr(c: char) -> bool {
    c.is_alphabetic() && !is_strong_rtl(c) && !is_combining_mark(c)
}

pub(super) fn mirror_bidi_char(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        _ => c,
    }
}

pub(super) fn is_number_separator(clusters: &[(String, bool)]) -> bool {
    clusters.len() == 1
        && weavon_ast::is_name!(
            clusters[0].0.as_str(),
            "." | "," | ":" | "/" | "\u{066B}" | "\u{066C}"
        )
}

pub(super) fn slice_actual_ranges(
    ranges: &[std::ops::Range<usize>],
    start: usize,
    end: usize,
) -> Vec<std::ops::Range<usize>> {
    ranges
        .iter()
        .filter_map(|r| {
            let s = r.start.max(start);
            let e = r.end.min(end);
            (s < e).then(|| s - start..e - start)
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BidiClass {
    Rtl,
    Ltr,
    Digit,
    Neutral,
}

pub(super) fn visual_rtl_to_logical_with_actual(
    text: &str,
    actual_ranges: &[std::ops::Range<usize>],
) -> String {
    visual_rtl_to_logical_with_base(text, actual_ranges, false)
}

pub(super) fn visual_rtl_to_logical_with_base(
    text: &str,
    actual_ranges: &[std::ops::Range<usize>],
    rtl_base: bool,
) -> String {
    if !text.chars().any(is_strong_rtl) {
        return text.to_owned();
    }
    let chars = chars_with_actual(text, actual_ranges);
    let clusters = bidi_clusters(&chars);

    let tokens = bidi_tokens(clusters);

    let has_ltr = tokens.iter().any(|(c, _)| *c == BidiClass::Ltr);
    let mut out = String::with_capacity(text.len());
    if rtl_base || !has_ltr {
        let leading_ws = text.bytes().take_while(|b| b.is_ascii_whitespace()).count();
        let trailing_ws = text
            .get(leading_ws..)
            .unwrap_or("")
            .bytes()
            .rev()
            .take_while(|b| b.is_ascii_whitespace())
            .count();
        let core_end = text.len().saturating_sub(trailing_ws);
        if leading_ws > 0 || trailing_ws > 0 {
            out.push_str(text.get(..leading_ws).unwrap_or(""));
            if leading_ws < core_end {
                let core = text.get(leading_ws..core_end).unwrap_or("");
                if actual_ranges.is_empty() {
                    out.push_str(&visual_rtl_to_logical_with_base(core, &[], rtl_base));
                } else {
                    let shifted = slice_actual_ranges(actual_ranges, leading_ws, core_end);
                    out.push_str(&visual_rtl_to_logical_with_base(core, &shifted, rtl_base));
                }
            }
            out.push_str(text.get(core_end..).unwrap_or(""));
            return out;
        }
        if !has_ltr {
            emit_reversed_rtl_span(&tokens, &mut out);
            return out;
        }
        push_rtl_base_mixed(&tokens, &mut out);
        return out;
    }
    push_ltr_base(&tokens, &mut out);
    out
}

fn chars_with_actual(text: &str, actual_ranges: &[std::ops::Range<usize>]) -> Vec<(char, bool)> {
    let mut chars: Vec<(char, bool)> = Vec::new();
    let mut range_idx = 0usize;
    for (byte_idx, c) in text.char_indices() {
        while range_idx < actual_ranges.len() && actual_ranges[range_idx].end <= byte_idx {
            range_idx += 1;
        }
        let from_actual = actual_ranges
            .get(range_idx)
            .is_some_and(|r| r.start <= byte_idx && byte_idx < r.end);
        chars.push((c, from_actual));
    }
    chars
}

fn bidi_clusters(chars: &[(char, bool)]) -> Vec<(String, bool, BidiClass)> {
    let mut clusters: Vec<(String, bool, BidiClass)> = Vec::with_capacity(chars.len());
    let mut idx = 0usize;
    while idx < chars.len() {
        let (c, from_actual) = chars[idx];
        if is_combining_mark(c) {
            // In visual RTL streams, combining marks precede their RTL base in
            // reversed order. Attach the mark run to the following RTL base and
            // restore logical mark order after the base.
            let mark_start = idx;
            while idx < chars.len() && is_combining_mark(chars[idx].0) {
                idx += 1;
            }
            if idx < chars.len() && is_strong_rtl(chars[idx].0) {
                let (base, base_actual) = chars[idx];
                idx += 1;
                let mut cluster = String::new();
                cluster.push(base);
                if let Some(marks) = chars.get(mark_start..idx - 1) {
                    for &(m, _) in marks.iter().rev() {
                        cluster.push(m);
                    }
                }
                clusters.push((cluster, base_actual, BidiClass::Rtl));
            } else if let Some((prev, _, _)) = clusters.last_mut() {
                if let Some(marks) = chars.get(mark_start..idx) {
                    for &(m, _) in marks {
                        prev.push(m);
                    }
                }
            } else {
                let s: String = chars
                    .get(mark_start..idx)
                    .unwrap_or(&[])
                    .iter()
                    .map(|&(m, _)| m)
                    .collect();
                clusters.push((s, from_actual, BidiClass::Neutral));
            }
            continue;
        }
        idx += 1;
        if is_strong_rtl(c) {
            clusters.push((c.to_string(), from_actual, BidiClass::Rtl));
        } else if is_strong_ltr(c) {
            let mut cluster = c.to_string();
            if idx < chars.len() && is_combining_mark(chars[idx].0) {
                let mut peek = idx;
                while peek < chars.len() && is_combining_mark(chars[peek].0) {
                    peek += 1;
                }
                if !(peek < chars.len() && is_strong_rtl(chars[peek].0)) {
                    if let Some(marks) = chars.get(idx..peek) {
                        for &(m, _) in marks {
                            cluster.push(m);
                        }
                    }
                    idx = peek;
                }
            }
            clusters.push((cluster, from_actual, BidiClass::Ltr));
        } else if is_digit_char(c) {
            clusters.push((c.to_string(), from_actual, BidiClass::Digit));
        } else {
            clusters.push((c.to_string(), from_actual, BidiClass::Neutral));
        }
    }
    clusters
}

fn bidi_tokens(clusters: Vec<(String, bool, BidiClass)>) -> Vec<(BidiClass, Vec<(String, bool)>)> {
    // Group adjacent clusters of the same BidiClass into tokens.
    let mut raw_tokens: Vec<(BidiClass, Vec<(String, bool)>)> = Vec::new();
    for (cluster, from_actual, class) in clusters {
        if let Some((last_class, list)) = raw_tokens.last_mut()
            && *last_class == class
        {
            list.push((cluster, from_actual));
            continue;
        }
        raw_tokens.push((class, vec![(cluster, from_actual)]));
    }

    // Merge common numeric separators between digit runs (UAX #9 W4/W6) so
    // decimals, grouped numbers, and times such as `45.6` stay forward.
    let mut tokens: Vec<(BidiClass, Vec<(String, bool)>)> = Vec::with_capacity(raw_tokens.len());
    let mut ti = 0usize;
    while ti < raw_tokens.len() {
        let mut cur = std::mem::take(&mut raw_tokens[ti].1);
        let class = raw_tokens.at(ti).0;
        if class == BidiClass::Digit {
            while ti + 2 < raw_tokens.len()
                && raw_tokens[ti + 1].0 == BidiClass::Neutral
                && is_number_separator(&raw_tokens[ti + 1].1)
                && raw_tokens[ti + 2].0 == BidiClass::Digit
            {
                cur.extend(std::mem::take(&mut raw_tokens[ti + 1].1));
                cur.extend(std::mem::take(&mut raw_tokens[ti + 2].1));
                ti += 2;
            }
        }
        tokens.push((class, cur));
        ti += 1;
    }
    tokens
}

/// Mixed RTL + LTR in an RTL-base visual line: group contiguous LTR
/// tokens (including numbers/neutrals strictly between two LTR tokens),
/// then reverse the groups so RTL comes first while LTR sub-sequences
/// stay forward.
fn push_rtl_base_mixed(tokens: &[(BidiClass, Vec<(String, bool)>)], out: &mut String) {
    let mut groups: Vec<(bool, std::ops::Range<usize>)> = Vec::new();
    let mut idx = 0usize;
    while idx < tokens.len() {
        if tokens[idx].0 == BidiClass::Ltr {
            let mut end = idx + 1;
            let mut scan = idx + 1;
            while let Some((cls, _)) = tokens.get(scan) {
                if *cls == BidiClass::Rtl {
                    break;
                }
                // UAX #9 W7: digits directly attached to an LTR token
                // (e.g. `X1`, `v2.0` without intervening whitespace) stay
                // forward inside the same LTR group, whereas a space-separated
                // number between LTR and RTL (e.g. `English 42 עברית`) stays
                // its own RTL-level group.
                if *cls == BidiClass::Ltr || (*cls == BidiClass::Digit && scan == end) {
                    end = scan + 1;
                }
                scan += 1;
            }
            groups.push((true, idx..end));
            idx = end;
        } else {
            groups.push((false, idx..idx + 1));
            idx += 1;
        }
    }
    for (is_ltr_group, range) in groups.into_iter().rev() {
        if is_ltr_group {
            for (_, list) in tokens.get(range).unwrap_or_default() {
                for (cluster, _) in list {
                    out.push_str(cluster);
                }
            }
        } else {
            emit_reversed_rtl_span(tokens.get(range).unwrap_or_default(), out);
        }
    }
}

fn push_ltr_base(tokens: &[(BidiClass, Vec<(String, bool)>)], out: &mut String) {
    let mut i = 0usize;
    while i < tokens.len() {
        if tokens.get(i).is_some_and(|t| t.0 == BidiClass::Rtl) {
            // Extend through neutral/digit tokens as long as another Rtl token follows
            // without any intervening Ltr token.
            let mut end = i + 1;
            let mut scan = i + 1;
            while let Some(tok) = tokens.get(scan) {
                if tok.0 == BidiClass::Ltr {
                    break;
                }
                if tok.0 == BidiClass::Rtl {
                    end = scan + 1;
                }
                scan += 1;
            }
            emit_reversed_rtl_span(tokens.get(i..end).unwrap_or_default(), out);
            i = end;
        } else {
            if let Some(tok) = tokens.get(i) {
                for (cluster, _) in &tok.1 {
                    out.push_str(cluster);
                }
            }
            i += 1;
        }
    }
}

pub(super) fn emit_reversed_rtl_span(
    tokens: &[(BidiClass, Vec<(String, bool)>)],
    out: &mut String,
) {
    for (class, list) in tokens.iter().rev() {
        match class {
            BidiClass::Rtl => {
                for (cluster, _) in list.iter().rev() {
                    out.push_str(cluster);
                }
            }
            BidiClass::Neutral => {
                for (cluster, from_actual) in list.iter().rev() {
                    if *from_actual {
                        out.push_str(cluster);
                    } else {
                        for c in cluster.chars() {
                            out.push(mirror_bidi_char(c));
                        }
                    }
                }
            }
            BidiClass::Digit | BidiClass::Ltr => {
                for (cluster, _) in list {
                    out.push_str(cluster);
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StrongDir {
    Ltr,
    Rtl,
}

/// Decides whether a visual left-to-right horizontal segment containing strong
/// RTL text has an RTL paragraph base direction (as opposed to an LTR line
/// with an embedded RTL phrase such as `"Hello עברית world"`).
pub(crate) fn segment_is_rtl_base(runs: &[&TextRun], page_box: [f64; 4], doc_is_rtl: bool) -> bool {
    let mut first_strong: Option<StrongDir> = None;
    let mut last_strong: Option<StrongDir> = None;
    let mut rtl_chars = 0usize;
    let mut ltr_chars = 0usize;
    let mut seen_ltr = false;
    let mut seen_digit_after_ltr = false;
    let mut has_middle_num = false;

    for run in runs {
        for c in run.text.chars() {
            if is_strong_rtl(c) {
                rtl_chars += 1;
                if first_strong.is_none() {
                    first_strong = Some(StrongDir::Rtl);
                }
                last_strong = Some(StrongDir::Rtl);
                if seen_digit_after_ltr {
                    has_middle_num = true;
                }
            } else if is_strong_ltr(c) {
                ltr_chars += 1;
                if first_strong.is_none() {
                    first_strong = Some(StrongDir::Ltr);
                }
                last_strong = Some(StrongDir::Ltr);
                seen_ltr = true;
            } else if is_digit_char(c) && seen_ltr && !has_middle_num {
                seen_digit_after_ltr = true;
            }
        }
    }
    if rtl_chars == 0 {
        return false;
    }
    match (first_strong, last_strong) {
        (Some(StrongDir::Rtl), Some(StrongDir::Rtl)) => true,
        (Some(StrongDir::Ltr), Some(StrongDir::Ltr)) => false,
        _ => {
            let size = runs
                .iter()
                .map(|r| r.font_size)
                .fold(0.0f64, f64::max)
                .max(1.0);
            let page_w = (page_box[2] - page_box[0]).max(0.0);
            if page_w > 0.0 {
                let seg_x0 = runs.first().map_or(0.0, |r| r.x);
                let seg_x1 = runs.last().map_or(0.0, |r| r.end_x.max(r.x));
                let seg_w = (seg_x1 - seg_x0).max(0.0);
                let left_gap = (seg_x0 - page_box[0]).max(0.0);
                let right_gap = (page_box[2] - seg_x1).max(0.0);
                if seg_w < page_w * 0.78 {
                    if right_gap + 2.0 * size < left_gap {
                        return true;
                    }
                    if left_gap + 2.0 * size < right_gap {
                        return false;
                    }
                }
            }
            if doc_is_rtl {
                return true;
            }
            if first_strong == Some(StrongDir::Ltr)
                && last_strong == Some(StrongDir::Rtl)
                && has_middle_num
            {
                return true;
            }
            rtl_chars >= ltr_chars
        }
    }
}

/// Partitions a visual left-to-right slice of runs on an RTL-base line into
/// logical reordering groups: contiguous strong-LTR runs (including neutral or
/// numeric runs strictly between two strong-LTR runs) form one forward group,
/// while every other run is a singleton group.
pub(crate) fn rtl_visual_groups(runs: &[&TextRun]) -> Vec<std::ops::Range<usize>> {
    let mut groups = Vec::with_capacity(runs.len());
    let mut idx = 0usize;
    while idx < runs.len() {
        let is_ltr_only =
            |r: &TextRun| r.text.chars().any(is_strong_ltr) && !r.text.chars().any(is_strong_rtl);
        if is_ltr_only(runs[idx]) {
            let mut end = idx + 1;
            let mut scan = idx + 1;
            while let Some(curr) = runs.get(scan) {
                if curr.text.chars().any(is_strong_rtl) {
                    break;
                }
                if curr.text.chars().any(is_strong_ltr) {
                    end = scan + 1;
                }
                scan += 1;
            }
            groups.push(idx..end);
            idx = end;
        } else {
            groups.push(idx..idx + 1);
            idx += 1;
        }
    }
    groups
}

/// Swaps outer leading/trailing ASCII whitespace around `core` when reversing
/// an RTL-level run between visual and logical order.
pub(super) fn rebuild_with_swapped_ws(raw: &str, core: &str) -> String {
    let lead = raw.starts_with(char::is_whitespace);
    let trail = raw.ends_with(char::is_whitespace);
    let mut rebuilt = String::with_capacity(raw.len());
    if trail && !core.is_empty() {
        rebuilt.push(' ');
    }
    rebuilt.push_str(core);
    if lead && !core.is_empty() {
        rebuilt.push(' ');
    }
    if core.is_empty() && (lead || trail) {
        rebuilt.push(' ');
    }
    rebuilt
}

/// Reorders visual-order RTL text runs extracted from PDF content streams back
/// into logical Unicode order (both within each run and across adjacent runs
/// on the same baseline with the same marked-content context).
pub(super) fn normalize_rtl_runs(
    runs: &mut [TextRun],
    actual_ranges: &[Vec<std::ops::Range<usize>>],
    page_box: [f64; 4],
    doc_is_rtl: bool,
    page_index: usize,
    mcid_dirs: &HashMap<(usize, i64), bool>,
) {
    if !runs.iter().any(|run| run.text.chars().any(is_strong_rtl)) {
        return;
    }
    let mut line_start = 0usize;
    while line_start < runs.len() {
        let mut line_end = line_start + 1;
        while line_end < runs.len() {
            let prev = &runs[line_end - 1];
            let curr = &runs[line_end];
            let size = prev.font_size.max(curr.font_size).max(0.1);
            if prev.mcid == curr.mcid
                && prev.is_artifact == curr.is_artifact
                && (prev.y - curr.y).abs() <= 0.4 * size
            {
                line_end += 1;
            } else {
                break;
            }
        }
        // Split each baseline into contiguous horizontal segments so wide
        // column/table gaps are never reordered across cells.
        let mut seg_start = line_start;
        while seg_start < line_end {
            let mut seg_end = seg_start + 1;
            while seg_end < line_end {
                let prev = runs.at(seg_end - 1);
                let curr = runs.at(seg_end);
                let size = prev.font_size.max(curr.font_size).max(0.1);
                if curr.x + 0.5 < prev.x || curr.x - prev.end_x >= 2.5 * size {
                    break;
                }
                seg_end += 1;
            }
            let has_rtl = runs
                .at(seg_start..seg_end)
                .iter()
                .any(|r| r.text.chars().any(is_strong_rtl));
            if !has_rtl {
                seg_start = seg_end;
                continue;
            }
            let rtl_base = runs
                .at(seg_start)
                .mcid
                .and_then(|mcid| mcid_dirs.get(&(page_index, mcid)).copied())
                .unwrap_or_else(|| {
                    let refs: Vec<&TextRun> = runs[seg_start..seg_end].iter().collect();
                    segment_is_rtl_base(&refs, page_box, doc_is_rtl)
                });
            let seg = &mut runs[seg_start..seg_end];
            let seg_actual = actual_ranges.get(seg_start..seg_end);
            if rtl_base {
                normalize_rtl_base_segment(seg, seg_actual);
            } else {
                normalize_ltr_base_segment(seg, seg_actual);
            }
            seg_start = seg_end;
        }
        line_start = line_end;
    }
}

fn normalize_rtl_base_segment(
    seg: &mut [TextRun],
    seg_actual: Option<&[Vec<std::ops::Range<usize>>]>,
) {
    if seg.len() == 1 {
        let ranges = seg_actual
            .and_then(|sa| sa.first())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        seg[0].text = visual_rtl_to_logical_with_base(&seg[0].text, ranges, true);
        seg[0].rtl_ordered = true;
    } else {
        let groups = {
            let refs: Vec<&TextRun> = seg.iter().collect();
            rtl_visual_groups(&refs)
        };
        let start_x = seg.first().map_or(0.0, |r| r.x);
        let widths: Vec<f64> = seg.iter().map(|r| (r.end_x - r.x).max(0.0)).collect();
        let gaps: Vec<f64> = seg
            .windows(2)
            .filter_map(|pair| match pair {
                [a, b] => Some((b.x - a.end_x).max(0.0)),
                _ => None,
            })
            .collect();

        for group in &groups {
            if group.len() == 1 {
                let i = group.start;
                let run = seg.at_mut(i);
                let ranges = seg_actual
                    .and_then(|sa| sa.get(i))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let trimmed_start = run.text.trim_start();
                let trim_left = run.text.len() - trimmed_start.len();
                let trimmed = trimmed_start.trim_end();
                let trim_right = trim_left + trimmed.len();
                let core = if trimmed.chars().any(is_strong_rtl) {
                    if ranges.is_empty() {
                        visual_rtl_to_logical_with_base(trimmed, &[], true)
                    } else {
                        let shifted = slice_actual_ranges(ranges, trim_left, trim_right);
                        visual_rtl_to_logical_with_base(trimmed, &shifted, true)
                    }
                } else {
                    trimmed.to_owned()
                };
                run.text = rebuild_with_swapped_ws(&run.text, &core);
            } else {
                // Keep multi-run LTR phrase order intact; swap only outer
                // leading/trailing spaces of the whole group.
                let first_lead = seg.at(group.start).text.starts_with(char::is_whitespace);
                let last_trail = seg.at(group.end - 1).text.ends_with(char::is_whitespace);
                if first_lead != last_trail {
                    if first_lead {
                        let trimmed = seg[group.start].text.trim_start().to_owned();
                        seg[group.start].text = trimmed;
                    } else {
                        seg[group.start].text.insert(0, ' ');
                    }
                    if last_trail {
                        let trimmed = seg[group.end - 1].text.trim_end().to_owned();
                        seg[group.end - 1].text = trimmed;
                    } else {
                        seg[group.end - 1].text.push(' ');
                    }
                }
            }
        }

        // Build logical index order by reversing the groups while keeping
        // each group's internal order intact.
        let mut order: Vec<usize> = Vec::with_capacity(seg.len());
        for group in groups.into_iter().rev() {
            order.extend(group);
        }
        let orig_runs: Vec<TextRun> = seg.to_vec();
        let mut cursor = start_x;
        for (pos, &orig_idx) in order.iter().enumerate() {
            let mut r = orig_runs.at(orig_idx).clone();
            let w = widths.copy_at(orig_idx);
            r.x = cursor;
            r.end_x = cursor + w;
            r.rtl_ordered = true;
            cursor = r.end_x;
            if let Some(&next_orig) = order.get(pos + 1) {
                let lo = orig_idx.min(next_orig);
                if let Some(&g) = gaps.get(lo) {
                    cursor += g;
                }
            }
            *seg.at_mut(pos) = r;
        }
    }
}

/// LTR-base line with embedded RTL span(s): reverse contiguous
/// RTL embedding spans (including preceding level-2 digit runs
/// whose separating space sits on the leading edge of the RTL
/// run, and digit/neutral runs bridged between RTL runs) and
/// convert individual RTL runs in place.
fn normalize_ltr_base_segment(
    seg: &mut [TextRun],
    seg_actual: Option<&[Vec<std::ops::Range<usize>>]>,
) {
    let mut idx = 0usize;
    let mut prev_end = 0usize;
    while idx < seg.len() {
        if !seg
            .get(idx)
            .is_some_and(|r| r.text.chars().any(is_strong_rtl))
        {
            idx += 1;
            continue;
        }
        let mut start = idx;
        if !seg[idx].text.chars().any(is_strong_ltr) {
            let mut back = idx;
            while back > prev_end && seg.at(back).text.starts_with(char::is_whitespace) {
                let prev = &seg[back - 1];
                let prev_has_ltr = prev.text.chars().any(is_strong_ltr);
                let prev_has_rtl = prev.text.chars().any(is_strong_rtl);
                if prev_has_ltr
                    || prev_has_rtl
                    || prev.text.ends_with(char::is_whitespace)
                    || !prev.text.chars().any(is_digit_char)
                {
                    break;
                }
                start = back - 1;
                back -= 1;
                // Continue across an immediately preceding neutral
                // separator run (e.g. `, `) if another level-2
                // digit run sits before it.
                if back > prev_end + 1
                    && seg[back - 1].text.starts_with(char::is_whitespace)
                    && !seg[back - 1].text.chars().any(is_strong_ltr)
                    && !seg[back - 1].text.chars().any(is_strong_rtl)
                    && !seg[back - 1].text.chars().any(is_digit_char)
                    && !seg[back - 1].text.ends_with(char::is_whitespace)
                {
                    back -= 1;
                }
            }
        }
        let mut end = idx + 1;
        let mut scan = idx + 1;
        while let Some(curr) = seg.get(scan) {
            let run_has_rtl = curr.text.chars().any(is_strong_rtl);
            let run_has_ltr = curr.text.chars().any(is_strong_ltr);
            if run_has_rtl && !run_has_ltr {
                end = scan + 1;
                scan += 1;
            } else if !run_has_ltr {
                scan += 1;
            } else {
                break;
            }
        }
        if end - start >= 2
            && !seg
                .get(idx)
                .is_some_and(|r| r.text.chars().any(is_strong_ltr))
        {
            if let Some(slice) = seg.get_mut(start..end) {
                let start_x = slice.first().map_or(0.0, |r| r.x);
                let widths: Vec<f64> = slice.iter().map(|r| (r.end_x - r.x).max(0.0)).collect();
                let gaps: Vec<f64> = slice
                    .windows(2)
                    .filter_map(|pair| match pair {
                        [a, b] => Some((b.x - a.end_x).max(0.0)),
                        _ => None,
                    })
                    .collect();
                for (offset, run) in slice.iter_mut().enumerate() {
                    let ranges = seg_actual
                        .and_then(|la| la.get(start + offset))
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let trimmed_start = run.text.trim_start();
                    let trim_left = run.text.len() - trimmed_start.len();
                    let trimmed = trimmed_start.trim_end();
                    let trim_right = trim_left + trimmed.len();
                    let core = if ranges.is_empty() {
                        visual_rtl_to_logical_with_actual(trimmed, &[])
                    } else {
                        let shifted = slice_actual_ranges(ranges, trim_left, trim_right);
                        visual_rtl_to_logical_with_actual(trimmed, &shifted)
                    };
                    run.text = rebuild_with_swapped_ws(&run.text, &core);
                }
                slice.reverse();
                let mut cursor = start_x;
                for (k, run) in slice.iter_mut().enumerate() {
                    let w = widths
                        .len()
                        .checked_sub(1 + k)
                        .and_then(|j| widths.get(j).copied())
                        .unwrap_or(0.0);
                    run.x = cursor;
                    run.end_x = cursor + w;
                    cursor = run.end_x;
                    if let Some(g) = gaps
                        .len()
                        .checked_sub(1 + k)
                        .and_then(|j| gaps.get(j).copied())
                    {
                        cursor += g;
                    }
                }
            }
        } else if let Some(slice) = seg.get_mut(idx..end) {
            for (offset, run) in slice.iter_mut().enumerate() {
                let ranges = seg_actual
                    .and_then(|la| la.get(idx + offset))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                run.text = visual_rtl_to_logical_with_actual(&run.text, ranges);
            }
        }
        prev_end = end;
        idx = end;
    }
    for run in seg.iter_mut() {
        run.rtl_ordered = true;
    }
}
