use super::*;
use weavon_ast::slicing::CopyExt as _;
use weavon_ast::slicing::SliceExt as _;

/// Bounding box `[x0, y0, x1, y1]` of `runs`.
pub(crate) fn runs_bbox(runs: &[&TextRun]) -> [f64; 4] {
    let mut x0 = f64::INFINITY;
    let mut y0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for r in runs {
        x0 = x0.min(r.x);
        x1 = x1.max(r.end_x.max(r.x));
        y0 = y0.min(r.y);
        y1 = y1.max(r.y + r.font_size.max(1.0));
    }
    if !x0.is_finite() {
        [0.0, 0.0, 0.0, 0.0]
    } else {
        [x0, y0, x1, y1]
    }
}

/// Groups borrowed runs into baseline-sorted lines, keeping raised small-font
/// superscript runs attached to their host baseline instead of splitting them
/// into separate lines.
pub(crate) fn lines_of_refs<'r>(runs: &[&'r TextRun]) -> Vec<Line<'r>> {
    let mut sorted: Vec<&'r TextRun> = runs
        .iter()
        .copied()
        .filter(|run| !run.is_artifact && !run.text.trim().is_empty())
        .collect();
    sorted.sort_cold_by(|a, b| b.y.total_cmp(&a.y).then(a.x.total_cmp(&b.x)));
    let mut lines: Vec<Line<'r>> = Vec::new();
    for run in sorted {
        match lines.last_mut() {
            Some(line) if (line.y - run.y).abs() <= 0.4 * line.size.max(run.font_size).max(0.1) => {
                line.runs.push(run);
                if run.font_size > line.size * 1.12 {
                    // Dominant body run arrived after a raised superscript run.
                    line.y = run.y;
                    line.size = run.font_size;
                } else {
                    line.size = line.size.max(run.font_size);
                }
            }
            _ => lines.push(Line {
                runs: vec![run],
                y: run.y,
                x0: run.x,
                size: run.font_size,
                spans: Vec::new(),
            }),
        }
    }

    // Merge orphaned tiny superscript lines into the body line directly beneath
    // them (for example when a superscript footnote marker rises > 0.4 * size).
    let mut merged: Vec<Line<'r>> = Vec::with_capacity(lines.len());
    let mut i = 0usize;
    while let Some(upper) = lines.get(i) {
        if let Some(lower) = lines.get(i + 1) {
            let upper_chars: usize = upper
                .runs
                .iter()
                .map(|r| r.text.trim().chars().count())
                .sum();
            let all_small = upper.runs.len() <= 3
                && upper_chars > 0
                && upper_chars <= 6
                && upper.runs.iter().all(|r| r.font_size <= 0.85 * lower.size);
            let dy = upper.y - lower.y;
            let lower_x0 = lower.runs.iter().map(|r| r.x).fold(f64::INFINITY, f64::min);
            let lower_x1 = lower
                .runs
                .iter()
                .map(|r| r.end_x.max(r.x))
                .fold(f64::NEG_INFINITY, f64::max);
            let within_x = upper
                .runs
                .iter()
                .all(|r| r.x >= lower_x0 - lower.size && r.end_x <= lower_x1 + 2.0 * lower.size);
            if all_small && dy > 0.08 * lower.size && dy <= 0.90 * lower.size && within_x {
                let mut combined = lower.runs.clone();
                combined.extend(upper.runs.iter().copied());
                merged.push(Line {
                    runs: combined,
                    y: lower.y,
                    x0: lower.x0,
                    size: lower.size,
                    spans: Vec::new(),
                });
                i += 2;
                continue;
            }
        }
        merged.push(Line {
            runs: upper.runs.clone(),
            y: upper.y,
            x0: upper.x0,
            size: upper.size,
            spans: Vec::new(),
        });
        i += 1;
    }

    for line in &mut merged {
        line.runs.sort_cold_by(|a, b| a.x.total_cmp(&b.x));
        // Anchor baseline y to the dominant non-superscript runs of the line.
        let max_size = line.runs.iter().map(|r| r.font_size).fold(0.0f64, f64::max);
        if max_size > 0.0 {
            line.size = max_size;
            let mut best_len = 0usize;
            for r in &line.runs {
                if r.font_size >= max_size * 0.90 {
                    let len = r.text.trim().chars().count();
                    if len > best_len {
                        best_len = len;
                        line.y = r.y;
                    }
                }
            }
        }
        line.x0 = line.runs.first().map_or(0.0, |r| r.x);
        let mut start = 0;
        for (offset, pair) in line.runs.windows(2).enumerate() {
            let [prev, cur] = *pair else {
                continue;
            };
            let index = offset + 1;
            let gap = cur.x - prev.end_x;
            if gap >= COLUMN_GAP * line.size {
                line.spans.push(start..index);
                start = index;
            }
        }
        line.spans.push(start..line.runs.len());
        // Reorder any un-normalized visual-order RTL spans (for example runs
        // emitted out of stream order on an untagged page) into logical order
        // while keeping contiguous LTR sub-sequences forward.
        for span in &line.spans {
            if let Some(slice) = line.runs.get_mut(span.clone())
                && slice.len() >= 2
                && slice
                    .iter()
                    .any(|r| r.text.chars().any(super::super::content::is_strong_rtl))
                && !slice.iter().all(|r| r.rtl_ordered)
                && super::super::content::segment_is_rtl_base(slice, [0.0; 4], false)
            {
                let groups = super::super::content::rtl_visual_groups(slice);
                let mut reordered = Vec::with_capacity(slice.len());
                for group in groups.into_iter().rev() {
                    reordered.extend_from_slice(slice.at(group));
                }
                slice.copy_all(&reordered);
            }
        }
    }
    merged
}

/// Computes the median vertical pitch between consecutive lines.
pub(crate) fn median_line_pitch(lines: &[Line<'_>], body: f64) -> f64 {
    let mut deltas: Vec<f64> = lines
        .windows(2)
        .filter_map(|pair| match pair {
            [a, b] => Some(a.y - b.y),
            _ => None,
        })
        .filter(|delta| *delta > 0.2 * body && *delta < 3.0 * body)
        .collect();
    if deltas.is_empty() {
        return 1.2 * body;
    }
    deltas.sort_cold_by(f64::total_cmp);
    deltas.get(deltas.len() / 2).copied().unwrap_or(1.2 * body)
}

/// Returns the number of words in `text` for the prose test. Chinese,
/// Japanese and Korean text has no spaces between words, so each two CJK
/// characters count as one word.
pub(super) fn prose_words(text: &str) -> usize {
    let cjk = text.chars().filter(|c| is_cjk(*c)).count();
    let spaced = text
        .split_whitespace()
        .filter(|word| !word.chars().all(is_cjk))
        .count();
    spaced + cjk.div_ceil(2)
}

/// Returns `true` for a Han, kana or Hangul character.
pub(super) fn is_cjk(c: char) -> bool {
    matches!(
        u32::from(c),
        0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF66..=0xFF9F
            | 0x20000..=0x3134F
    )
}

/// Returns `true` when splitting `runs` at `cut_x` yields two genuine prose
/// columns rather than a narrow data table.
pub(super) fn is_prose_column_split(left: &[&TextRun], right: &[&TextRun], body: f64) -> bool {
    let left_lines = lines_of_refs(left);
    let right_lines = lines_of_refs(right);
    if left_lines.len() < 2 || right_lines.len() < 2 {
        return false;
    }
    let stats = |lines: &[Line<'_>]| -> (f64, f64, f64) {
        let mut max_w = 0.0f64;
        let mut sum_chars = 0usize;
        let mut sum_words = 0usize;
        for line in lines {
            let x0 = line.runs.first().map_or(0.0, |r| r.x);
            let x1 = line.runs.last().map_or(0.0, |r| r.end_x.max(r.x));
            max_w = max_w.max(x1 - x0);
            let text = line.text();
            sum_chars += text.chars().count();
            sum_words += prose_words(&text);
        }
        let n = lines.len().max(1) as f64;
        (max_w, sum_chars as f64 / n, sum_words as f64 / n)
    };
    let (lw, lchars, lwords) = stats(&left_lines);
    let (rw, rchars, rwords) = stats(&right_lines);

    // Narrow 2-column key/value tables have short cells on at least one side
    // and identical row Y baselines. Prose columns are wide (>= 10 * body) with
    // multi-word sentences, or have staggered vertical baselines.
    let wide_prose = lw >= 10.0 * body
        && rw >= 10.0 * body
        && (lwords >= 2.5 || rwords >= 2.5)
        && (lchars >= 16.0 || rchars >= 16.0);
    if wide_prose {
        return true;
    }

    // Check staggered baselines (independent paragraphs / headings across columns)
    // in O(L + R) using the fact that both line lists are sorted by descending Y.
    if left_lines.len() >= 3 && right_lines.len() >= 3 {
        let tol = 0.45 * body.max(1.0);
        let unmatched = |a: &[Line<'_>], b: &[Line<'_>]| -> usize {
            let mut j = 0usize;
            let mut count = 0usize;
            for line in a {
                while j < b.len() && b[j].y > line.y + tol {
                    j += 1;
                }
                let matched = j < b.len() && (b[j].y - line.y).abs() <= tol;
                if !matched {
                    count += 1;
                }
            }
            count
        };
        let unmatched_left = unmatched(&left_lines, &right_lines);
        let unmatched_right = unmatched(&right_lines, &left_lines);
        let total = left_lines.len() + right_lines.len();
        if (unmatched_left + unmatched_right) * 5 > total && (lchars >= 12.0 || rchars >= 12.0) {
            return true;
        }
    }
    false
}

/// Returns the subset of ruled table bounding boxes that actually contain at
/// least two runs from `runs`.
pub(super) fn active_ruled_tables(runs: &[&TextRun], table_boxes: &[[f64; 4]]) -> Vec<[f64; 4]> {
    if table_boxes.is_empty() || runs.len() < 2 {
        return Vec::new();
    }
    table_boxes
        .iter()
        .copied()
        .filter(|tb| {
            runs.iter()
                .filter(|r| {
                    let cx = (r.x + r.end_x) * 0.5;
                    let cy = r.y + 0.35 * r.font_size;
                    cx >= tb[0] - 3.0 && cx <= tb[2] + 3.0 && cy >= tb[1] - 3.0 && cy <= tb[3] + 3.0
                })
                .take(2)
                .count()
                >= 2
        })
        .collect()
}

/// Returns `true` when `line` lies inside ruled table bounding box `tb`.
pub(super) fn line_in_ruled_table(line: &Line<'_>, tb: [f64; 4]) -> bool {
    let cy = line.y + 0.35 * line.size;
    if cy < tb[1] - 3.0 || cy > tb[3] + 3.0 {
        return false;
    }
    let lx0 = line.runs.first().map_or(0.0, |r| r.x);
    let lx1 = line.runs.last().map_or(0.0, |r| r.end_x.max(r.x));
    lx0 >= tb[0] - 6.0 && lx1 <= tb[2] + 6.0
}

/// Recursively segments page runs into reading-order regions via XY-cut,
/// incorporating vector rules, ruled-table boundaries, and full-width graphic
/// barriers.
pub(crate) fn segment_regions_with_layout<'r>(
    runs: &[&'r TextRun],
    rules: &[PageRule],
    graphics: &[PageGraphic],
    media_box: [f64; 4],
    body: f64,
    rtl: bool,
    context: &Context,
) -> Result<Vec<Region<'r>>> {
    let table_boxes = ruled_table_bboxes(rules, body, context)?;
    let mut out = Vec::new();
    segment_rec(
        runs,
        rules,
        graphics,
        &table_boxes,
        media_box,
        body,
        rtl,
        0,
        RegionKind::FullWidth,
        context,
        &mut out,
    )?;
    Ok(out)
}

#[allow(
    clippy::too_many_arguments,
    reason = "the recursion passes the page geometry and the output as separate arguments"
)]
pub(super) fn segment_rec<'r>(
    runs: &[&'r TextRun],
    rules: &[PageRule],
    graphics: &[PageGraphic],
    table_boxes: &[[f64; 4]],
    media_box: [f64; 4],
    body: f64,
    rtl: bool,
    depth: usize,
    kind: RegionKind,
    context: &Context,
    out: &mut Vec<Region<'r>>,
) -> Result<()> {
    context.check_deadline()?;
    if runs.is_empty() {
        return Ok(());
    }
    if depth >= MAX_XY_CUT_DEPTH || runs.len() < 4 {
        out.push(Region {
            runs: runs.to_vec(),
            kind,
        });
        return Ok(());
    }

    let lines = lines_of_refs(runs);

    // 1. If full-width lines, ruled tables, or graphics sit above/between/below
    //    a clean vertical gutter, split into horizontal bands first so titles,
    //    abstracts, full-width ruled tables, and mid-page figures read in order.
    if let Some(bands) =
        find_spanning_band_split(runs, &lines, graphics, table_boxes, media_box, body)
    {
        for band in bands {
            segment_rec(
                &band,
                rules,
                graphics,
                table_boxes,
                media_box,
                body,
                rtl,
                depth + 1,
                RegionKind::FullWidth,
                context,
                out,
            )?;
        }
        return Ok(());
    }

    // 2. Clean horizontal split separating a column zone from a single-column zone
    //    or separating small-print footnotes at the bottom.
    if let Some(cut_y) = find_horizontal_cut(runs, &lines, rules, table_boxes, body) {
        let top: Vec<&TextRun> = runs.iter().copied().filter(|r| r.y >= cut_y).collect();
        let bottom: Vec<&TextRun> = runs.iter().copied().filter(|r| r.y < cut_y).collect();
        let bottom_kind = if bottom
            .iter()
            .all(|r| r.font_size <= body * 0.90 && r.font_size > 0.0)
        {
            RegionKind::Footnote
        } else {
            kind
        };
        segment_rec(
            &top,
            rules,
            graphics,
            table_boxes,
            media_box,
            body,
            rtl,
            depth + 1,
            kind,
            context,
            out,
        )?;
        segment_rec(
            &bottom,
            rules,
            graphics,
            table_boxes,
            media_box,
            body,
            rtl,
            depth + 1,
            bottom_kind,
            context,
            out,
        )?;
        return Ok(());
    }

    // 3. Clean vertical prose-column cut (supports 2, 3, ... columns recursively).
    if let Some(cut_x) = find_vertical_cut(runs, table_boxes, body) {
        let left: Vec<&TextRun> = runs
            .iter()
            .copied()
            .filter(|r| (r.x + r.end_x) * 0.5 < cut_x)
            .collect();
        let right: Vec<&TextRun> = runs
            .iter()
            .copied()
            .filter(|r| (r.x + r.end_x) * 0.5 >= cut_x)
            .collect();
        if rtl {
            segment_rec(
                &right,
                rules,
                graphics,
                table_boxes,
                media_box,
                body,
                rtl,
                depth + 1,
                RegionKind::Column,
                context,
                out,
            )?;
            segment_rec(
                &left,
                rules,
                graphics,
                table_boxes,
                media_box,
                body,
                rtl,
                depth + 1,
                RegionKind::Column,
                context,
                out,
            )?;
        } else {
            segment_rec(
                &left,
                rules,
                graphics,
                table_boxes,
                media_box,
                body,
                rtl,
                depth + 1,
                RegionKind::Column,
                context,
                out,
            )?;
            segment_rec(
                &right,
                rules,
                graphics,
                table_boxes,
                media_box,
                body,
                rtl,
                depth + 1,
                RegionKind::Column,
                context,
                out,
            )?;
        }
        return Ok(());
    }

    out.push(Region {
        runs: runs.to_vec(),
        kind,
    });
    Ok(())
}
