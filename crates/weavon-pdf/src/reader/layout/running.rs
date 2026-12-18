use super::*;

/// Identifies text run indices on each page that belong to repeated running
/// headers or footers across documents with 3 or more pages.
pub(crate) fn running_header_footer_runs(
    contents: &[PageContent],
    page_boxes: &[[f64; 4]],
    body: f64,
) -> Vec<Vec<usize>> {
    let page_count = contents.len();
    let mut ignored: Vec<Vec<usize>> = (0..page_count).map(|_| Vec::new()).collect();
    if page_count < 3 {
        return ignored;
    }

    // Group lines near top 12% or bottom 12% of each page by (band, y_bucket, normalized_text).
    type Key = (u8, i32, String);
    let mut occurrences: Vec<(Key, (usize, Vec<usize>))> = Vec::new();
    let bucket_size = (body * 0.9).max(6.0);

    for (page_idx, content) in contents.iter().enumerate() {
        let [_, box_y0, _, box_y1] = page_boxes
            .get(page_idx)
            .copied()
            .unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let y_min = box_y0.min(box_y1);
        let height = (box_y1 - box_y0).abs().max(1.0);

        let mut indexed: Vec<(usize, &TextRun)> = content
            .runs
            .iter()
            .enumerate()
            .filter(|(_, r)| !r.is_artifact && !r.text.trim().is_empty())
            .collect();
        indexed.sort_cold_by(|a, b| b.1.y.total_cmp(&a.1.y).then(a.1.x.total_cmp(&b.1.x)));

        type LineGroup<'r> = (f64, f64, Vec<(usize, &'r TextRun)>);
        let mut line_groups: Vec<LineGroup<'_>> = Vec::new();
        for (run_idx, run) in indexed {
            if let Some(last) = line_groups.last_mut()
                && (last.0 - run.y).abs() <= 0.4 * last.1.max(run.font_size).max(0.1)
            {
                last.1 = last.1.max(run.font_size);
                last.2.push((run_idx, run));
                continue;
            }
            line_groups.push((run.y, run.font_size, vec![(run_idx, run)]));
        }

        let top_cut = y_min + height * 0.88;
        let outer_top_cut = y_min + height * 0.93;
        let bot_cut = y_min + height * 0.12;
        let outer_bot_cut = y_min + height * 0.07;
        let line_ys: Vec<f64> = line_groups.iter().map(|(y, _, _)| *y).collect();
        let line_count = line_ys.len();
        for (line_idx, (y, size, mut group)) in line_groups.into_iter().enumerate() {
            // Never strip heading-sized lines or first-page titles.
            if size > body * 1.15 || (page_idx == 0 && size > body * 1.10) {
                continue;
            }
            let band = if y >= top_cut {
                1u8
            } else if y <= bot_cut {
                2u8
            } else {
                continue;
            };
            group.sort_cold_by(|a, b| a.1.x.total_cmp(&b.1.x));
            let text: String = group
                .iter()
                .map(|(_, r)| r.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let norm = normalize_running_text(&text);
            if norm.is_empty() || norm.chars().count() > 140 {
                continue;
            }
            // Be conservative about body-sized multi-word lines inside the inner
            // top/bottom bands (e.g. normal 1-inch body text starting at y = 720):
            // require either smaller-than-body font, outer margin position, a clear
            // vertical gap separating the outermost line from body text, or a pure
            // page-number line.
            let smaller_font = size <= body * 0.94;
            let page_num_only = is_running_page_number_only(&norm);
            if !smaller_font && !page_num_only {
                let is_margin_separated = if band == 1 {
                    let in_outer = y >= outer_top_cut;
                    let gap_below = line_ys.get(line_idx + 1).map(|next_y| y - next_y);
                    in_outer || (line_idx == 0 && gap_below.is_none_or(|g| g >= 1.8 * body))
                } else {
                    let in_outer = y <= outer_bot_cut;
                    let gap_above = line_idx
                        .checked_sub(1)
                        .and_then(|prev| line_ys.get(prev))
                        .map(|prev_y| prev_y - y);
                    in_outer
                        || (line_idx + 1 == line_count && gap_above.is_none_or(|g| g >= 1.8 * body))
                };
                if !is_margin_separated {
                    continue;
                }
            }
            let rel_y = y - y_min;
            let y_bucket = (rel_y / bucket_size).round() as i32;
            let run_indices: Vec<usize> = group.into_iter().map(|(idx, _)| idx).collect();
            occurrences.push(((band, y_bucket, norm), (page_idx, run_indices)));
        }
    }

    occurrences.sort_cold_by(|a, b| a.0.cmp(&b.0));
    let min_pages = 3usize.max((page_count * 6).div_ceil(10));
    let mut start = 0;
    while let Some(first_occ) = occurrences.get(start) {
        let mut end = start + 1;
        while occurrences.get(end).is_some_and(|o| o.0 == first_occ.0) {
            end += 1;
        }
        let entries = occurrences.get(start..end).unwrap_or(&[]);
        start = end;
        let mut distinct_pages: Vec<usize> = Vec::new();
        for (_, (page_idx, _)) in entries {
            if !distinct_pages.contains(page_idx) {
                distinct_pages.push(*page_idx);
            }
        }
        let standard_match = distinct_pages.len() >= min_pages;
        // On a 3-page paper whose title page (page 0) omits the running header,
        // pages 1 and 2 carry the identical margin line.
        let title_page_omit =
            page_count == 3 && distinct_pages.len() == 2 && !distinct_pages.contains(&0);
        // Alternating verso/recto headers on 6+ page documents (all even or all odd).
        let alternating = page_count >= 6
            && distinct_pages.len() >= 3
            && distinct_pages.len() * 2 >= page_count.saturating_sub(2)
            && (distinct_pages.iter().all(|p| p % 2 == 0)
                || distinct_pages.iter().all(|p| p % 2 == 1));
        if standard_match || title_page_omit || alternating {
            for (_, (page_idx, run_indices)) in entries {
                if let Some(page_ign) = ignored.get_mut(*page_idx) {
                    for &r in run_indices {
                        if !page_ign.contains(&r) {
                            page_ign.push(r);
                        }
                    }
                }
            }
        }
    }
    ignored
}

/// Returns `true` when `token` (already lowercase ASCII) is a valid canonical
/// Roman numeral in `1..=3999`.
pub(super) fn is_roman_numeral(token: &str) -> bool {
    if token.is_empty() || token.len() > 12 {
        return false;
    }
    let bytes = token.as_bytes();
    if !bytes
        .iter()
        .all(|&b| matches!(b, b'i' | b'v' | b'x' | b'l' | b'c' | b'd' | b'm'))
    {
        return false;
    }
    let mut i = 0usize;
    let mut consume = |patterns: &str| {
        let rest = bytes.get(i..).unwrap_or(&[]);
        for pat in patterns.split(' ') {
            if rest.starts_with(pat.as_bytes()) {
                i += pat.len();
                return;
            }
        }
    };
    consume("mmm mm m");
    consume("cm dccc dcc dc d cd ccc cc c");
    consume("xc lxxx lxx lx l xl xxx xx x");
    consume("ix viii vii vi v iv iii ii i");
    i == bytes.len()
}

/// Returns `true` when `norm` (output of [`normalize_running_text`]) is solely
/// a page-number indicator (such as `#`, `- # -`, `page #`, `p. #`, or `# / #`).
pub(super) fn is_running_page_number_only(norm: &str) -> bool {
    let mut saw_hash = false;
    for tok in norm.split(' ') {
        let stripped = tok.trim_matches(|c: char| {
            matches!(c, '-' | '–' | '—' | '|' | '/' | '(' | ')' | '[' | ']' | '.')
        });
        if stripped == "#" {
            saw_hash = true;
        } else if stripped.is_empty() || weavon_ast::is_name!(tok, "page" | "p." | "pp." | "of") {
            continue;
        } else {
            return false;
        }
    }
    saw_hash
}

/// Normalizes running header/footer text so page numbers match across pages:
/// contiguous digit runs and standalone or `page`/`p.`-prefixed Roman numeral
/// page numbers normalize to `#`, and whitespace is collapsed.
pub(super) fn normalize_running_text(text: &str) -> String {
    let mut collapsed = String::with_capacity(text.len());
    let mut prev_space = true;
    let mut prev_digit = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
            prev_digit = false;
        } else if ch.is_ascii_digit() {
            if !prev_digit {
                collapsed.push('#');
                prev_digit = true;
            }
            prev_space = false;
        } else {
            collapsed.push(ch.to_ascii_lowercase());
            prev_space = false;
            prev_digit = false;
        }
    }
    let collapsed = collapsed.trim_end();
    if collapsed.is_empty() {
        return String::new();
    }
    // Tokenize on whitespace to normalize Roman numeral page numbers ONLY when
    // the token is a standalone margin numeral (possibly wrapped in separator
    // punctuation like `- iv -`) or directly follows a page-number prefix
    // (`page`, `p.`, `pp.`). Never collapse Roman suffixes on body lines like
    // `Treatment group I / II / III`.
    let tokens: Vec<&str> = collapsed.split(' ').collect();
    let total = tokens.len();
    let is_sep_token =
        |t: &str| !t.is_empty() && t.chars().all(|c| matches!(c, '-' | '–' | '—' | '|' | '/'));
    let mut out = Vec::with_capacity(total);
    for (idx, &tok) in tokens.iter().enumerate() {
        let stripped = tok.trim_matches(|c: char| {
            matches!(c, '-' | '–' | '—' | '|' | '/' | '(' | ')' | '[' | ']' | '.')
        });
        let standalone_roman_line = tokens
            .iter()
            .enumerate()
            .all(|(j, t)| j == idx || is_sep_token(t));
        let prev = idx.checked_sub(1).and_then(|p| tokens.get(p)).copied();
        let prev_is_page_prefix = matches!(prev, Some("page" | "p." | "pp."));
        let prev_is_sep = prev.is_some_and(is_sep_token);
        if !stripped.is_empty()
            && is_roman_numeral(stripped)
            && (standalone_roman_line || prev_is_page_prefix || prev_is_sep)
        {
            out.push(tok.replacen(stripped, "#", 1));
        } else {
            out.push(tok.to_owned());
        }
    }
    out.join(" ")
}

/// Returns `true` when strong RTL script characters outnumber strong LTR
/// letters in `runs` (sampling up to 256 alphabetic characters so huge text
/// pages stay O(1)).
pub(super) fn is_mostly_rtl(runs: &[&TextRun]) -> bool {
    let mut rtl = 0usize;
    let mut ltr = 0usize;
    for run in runs {
        for ch in run.text.chars() {
            let cp = ch as u32;
            if matches!(
                cp,
                0x0590..=0x05FF
                    | 0x0600..=0x06FF
                    | 0x0750..=0x077F
                    | 0x08A0..=0x08FF
                    | 0xFB1D..=0xFDFF
                    | 0xFE70..=0xFEFF
            ) {
                rtl += 1;
            } else if ch.is_alphabetic() {
                ltr += 1;
            }
            if rtl + ltr >= 256 {
                return rtl > ltr && rtl >= 3;
            }
        }
    }
    rtl > ltr && rtl >= 3
}
