use super::*;

pub(super) const MAX_TABLE_COLUMNS: usize = 512;

pub(super) struct BuiltTableFlows {
    pub(super) flows: Vec<(Vec<CellFlow>, Vec<SpannedGap>)>,
    pub(super) columns: usize,
    pub(super) truncated_columns: bool,
    pub(super) natural: Vec<f64>,
    pub(super) minimum: Vec<f64>,
    pub(super) spanned_metrics: Vec<(usize, usize, f64, f64)>,
}

pub(super) fn collect_table_sections(table: &Table) -> Vec<Vec<(&Row, RowHeads)>> {
    let mut sections: Vec<Vec<(&Row, RowHeads)>> = Vec::new();
    if !table.head.rows.is_empty() {
        let heads = RowHeads::All;
        sections.push(table.head.rows.iter().map(|row| (row, heads)).collect());
    }
    for body in &table.bodies {
        let heads = RowHeads::Leading(usize::try_from(body.row_head_columns).unwrap_or(0));
        let mut sec: Vec<(&Row, RowHeads)> = Vec::with_capacity(body.head.len() + body.body.len());
        sec.extend(body.head.iter().map(|row| (row, RowHeads::All)));
        sec.extend(body.body.iter().map(|row| (row, heads)));
        if !sec.is_empty() {
            sections.push(sec);
        }
    }
    if !table.foot.rows.is_empty() {
        let heads = RowHeads::Leading(0);
        sections.push(table.foot.rows.iter().map(|row| (row, heads)).collect());
    }
    sections
}

pub(super) fn estimate_table_columns(table: &Table, sections: &[Vec<(&Row, RowHeads)>]) -> usize {
    sections
        .iter()
        .flat_map(|sec| sec.iter())
        .map(|(row, _)| {
            row.cells
                .iter()
                .map(|c| usize::try_from(c.col_span.max(1)).unwrap_or(1))
                .sum::<usize>()
        })
        .chain([table.col_specs.len()])
        .max()
        .unwrap_or(0)
        .min(MAX_TABLE_COLUMNS)
}

/// Distributes `col_span > 1` cell natural and minimum widths across their
/// spanned columns (CSS Tables Level 3 §4.2), ascending by span length so
/// narrower column groups settle before wider banner spans.
pub(super) fn distribute_spanned_widths(
    spanned: &[(usize, usize, f64, f64)],
    natural: &mut [f64],
    minimum: &mut [f64],
    cell_pad_2x: f64,
) {
    if spanned.is_empty() || natural.is_empty() {
        return;
    }
    let mut ordered = spanned.to_vec();
    ordered.sort_cold_by_key(|&(_, span, _, _)| span);
    for (col, span, cell_nat, cell_min) in ordered {
        if span <= 1 || col >= natural.len() {
            continue;
        }
        let end = (col + span).min(natural.len());
        let actual_span = end - col;
        if actual_span <= 1 {
            continue;
        }
        let internal_pad = (actual_span - 1) as f64 * cell_pad_2x;
        let need_min = (cell_min - internal_pad).max(0.0);
        let cur_min: f64 = minimum.get(col..end).unwrap_or(&[]).iter().sum();
        if cur_min + 1e-4 < need_min {
            let deficit = need_min - cur_min;
            let weight_sum: f64 = natural.get(col..end).unwrap_or(&[]).iter().sum();
            for k in col..end {
                let share = if weight_sum > 1e-4 {
                    natural.get(k).copied().unwrap_or(0.0) / weight_sum
                } else {
                    1.0 / actual_span as f64
                };
                if let Some(m) = minimum.get_mut(k) {
                    *m += deficit * share;
                }
                if let Some(n) = natural.get_mut(k) {
                    let m_val = minimum.get(k).copied().unwrap_or(0.0);
                    *n = n.max(m_val);
                }
            }
        }
        let need_nat = (cell_nat - internal_pad).max(0.0);
        let cur_nat: f64 = natural.get(col..end).unwrap_or(&[]).iter().sum();
        if cur_nat + 1e-4 < need_nat {
            let deficit = need_nat - cur_nat;
            for k in col..end {
                let share = if cur_nat > 1e-4 {
                    natural.get(k).copied().unwrap_or(0.0) / cur_nat
                } else {
                    1.0 / actual_span as f64
                };
                if let Some(n) = natural.get_mut(k) {
                    *n += deficit * share;
                }
            }
        }
    }
}

/// Chooses compact horizontal padding and (when needed) a readable font size
/// floor for wide portrait tables so dense business/academic tables with merged
/// headers fit cleanly without requiring landscape orientation.
pub(super) fn select_table_density(
    columns: usize,
    minimum: &[f64],
    available: f64,
    base_size: f64,
    base_pad: f64,
) -> (f64, f64) {
    if columns <= 1 || columns > 24 || available <= 0.0 || !available.is_finite() {
        return (base_size, base_pad);
    }
    let min_content: f64 = minimum.iter().sum();
    let min_total_base = min_content + 2.0 * base_pad * columns as f64;
    let per_col = available / columns as f64;
    if min_total_base <= available + 0.5 && per_col >= base_size * 2.5 {
        return (base_size, base_pad);
    }
    let compact_pad = ((available - min_content) / (2.0 * columns as f64)).clamp(1.75, base_pad);
    let min_total_pad = min_content + 2.0 * compact_pad * columns as f64;
    if min_total_pad <= available + 0.5 && per_col >= base_size * 2.5 {
        return (base_size, compact_pad);
    }
    let avail_content = (available - 2.0 * compact_pad * columns as f64).max(1.0);
    let scale_for_min = if min_content > avail_content {
        avail_content / min_content
    } else {
        1.0
    };
    let scale_for_col = per_col / (base_size * 2.5);
    let target_scale = scale_for_min.min(scale_for_col).clamp(0.70, 1.0);
    let eff_size = base_size * target_scale;
    let scaled_min_total = min_content * target_scale + 2.0 * compact_pad * columns as f64;
    if target_scale < 0.98 && scaled_min_total <= available * 1.04 && per_col >= eff_size * 2.1 {
        (eff_size, compact_pad)
    } else {
        (base_size, base_pad)
    }
}

/// Partitions an ultra-wide table into horizontal column bands, preferring
/// column-span-safe cuts so merged column groups stay intact while still
/// handling full-width banner spans cleanly.
pub(super) fn plan_table_bands(
    columns: usize,
    minimum: &[f64],
    flows: &[(Vec<CellFlow>, Vec<SpannedGap>)],
    available: f64,
    pad: f64,
    size: f64,
) -> Vec<Range<usize>> {
    if columns == 0 {
        return Vec::new();
    }
    // A boundary `c` in `1..columns` is span-safe when no non-banner cell crosses it.
    let mut span_safe = vec![true; columns + 1];
    for (cells, _) in flows {
        for cell in cells {
            if cell.col_span > 1 && !(cell.col == 0 && cell.col_span == columns) {
                let end = (cell.col + cell.col_span).min(columns);
                for slot in span_safe.get_mut(cell.col + 1..end).unwrap_or(&mut []) {
                    *slot = false;
                }
            }
        }
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    while start < columns {
        let mut end = start;
        let mut used = 0.0f64;
        while let Some(&min_w) = minimum.get(end) {
            let col_need = (min_w + 2.0 * pad).max(size * 3.0);
            if end > start && used + col_need > available {
                break;
            }
            used += col_need;
            end += 1;
        }
        if end == start {
            end = (start + 1).min(columns);
        }
        if end < columns && !span_safe.get(end).copied().unwrap_or(true) {
            // Pull back to the nearest span-safe cut if it keeps at least 45% width.
            let mut candidate = end;
            let mut width_at_candidate = used;
            while candidate > start + 1 {
                candidate -= 1;
                let dropped = minimum
                    .get(candidate)
                    .map_or(size * 3.0, |&m| (m + 2.0 * pad).max(size * 3.0));
                width_at_candidate -= dropped;
                if span_safe.get(candidate).copied().unwrap_or(false)
                    && width_at_candidate >= available * 0.45
                {
                    end = candidate;
                    break;
                }
            }
        }
        out.push(start..end);
        start = end;
    }
    out
}

/// Gives each column a width. Relative widths from the table come first.
/// Else each column gets its longest word and shares the rest of the width
/// in proportion to its natural width. When a width is not a finite,
/// non-negative number, all columns get the same width.
pub(super) fn column_widths(
    table: &Table,
    natural: &[f64],
    minimum: &[f64],
    available: f64,
    padding: f64,
) -> Vec<f64> {
    let widths = shared_widths(table, natural, minimum, available, padding);
    if widths
        .iter()
        .all(|width| width.is_finite() && *width >= 0.0)
    {
        widths
    } else {
        vec![available / natural.len().max(1) as f64; natural.len()]
    }
}

pub(super) fn shared_widths_slice(
    natural: &[f64],
    minimum: &[f64],
    available: f64,
    padding: f64,
) -> Vec<f64> {
    let columns = natural.len();
    if columns == 0 {
        return Vec::new();
    }
    let natural: Vec<f64> = natural.iter().map(|width| width + padding).collect();
    let minimum: Vec<f64> = minimum
        .iter()
        .zip(&natural)
        .map(|(width, limit)| (width + padding).min(*limit))
        .collect();
    let natural_total: f64 = natural.iter().sum();
    let minimum_total: f64 = minimum.iter().sum();
    let widths = if natural_total <= available && natural_total > 0.0 {
        let extra = available - natural_total;
        natural
            .iter()
            .map(|width| width + extra * width / natural_total)
            .collect()
    } else if minimum_total <= available && minimum_total > 0.0 {
        let extra = available - minimum_total;
        let spread: f64 = natural.iter().zip(&minimum).map(|(n, m)| n - m).sum();
        natural
            .iter()
            .zip(&minimum)
            .map(|(n, m)| {
                if spread > 0.0 {
                    m + extra * (n - m) / spread
                } else {
                    m + extra / columns as f64
                }
            })
            .collect()
    } else if minimum_total > 0.0 {
        minimum
            .iter()
            .map(|width| available * width / minimum_total)
            .collect()
    } else {
        vec![available / columns as f64; columns]
    };
    if widths
        .iter()
        .all(|width| width.is_finite() && *width >= 0.0)
    {
        widths
    } else {
        vec![available / columns as f64; columns]
    }
}

pub(super) fn shared_widths(
    table: &Table,
    natural: &[f64],
    minimum: &[f64],
    available: f64,
    padding: f64,
) -> Vec<f64> {
    let columns = natural.len();
    // Relative widths apply only when each column has a valid one, so a
    // missing or invalid spec never moves a width to another column.
    let relative: Option<Vec<f64>> = (table.col_specs.len() == columns)
        .then(|| {
            table
                .col_specs
                .iter()
                .map(|spec| match spec.width {
                    ColWidth::ColWidth(fraction) if fraction.is_finite() && fraction > 0.0 => {
                        Some(fraction)
                    }
                    _ => None,
                })
                .collect()
        })
        .flatten();
    if let Some(relative) = relative {
        let total: f64 = relative.iter().sum();
        let scale = if total > 1.0 {
            available / total
        } else {
            available
        };
        let mut out: Vec<f64> = relative.iter().map(|fraction| fraction * scale).collect();
        let alloc_total: f64 = out.iter().sum();
        let min_req: Vec<f64> = minimum.iter().map(|m| m + padding).collect();
        let min_req_total: f64 = min_req.iter().sum();
        if min_req_total <= alloc_total + 0.5 {
            let deficit: f64 = out
                .iter()
                .zip(&min_req)
                .map(|(w, m)| (m - w).max(0.0))
                .sum();
            let surplus: f64 = out
                .iter()
                .zip(&min_req)
                .map(|(w, m)| (w - m).max(0.0))
                .sum();
            if deficit > 0.5 && surplus >= deficit {
                let take_ratio = deficit / surplus;
                for (w, &m) in out.iter_mut().zip(&min_req) {
                    if *w < m {
                        *w = m;
                    } else if *w > m {
                        *w -= (*w - m) * take_ratio;
                    }
                }
            }
        } else if min_req_total <= available + 0.5 {
            // Explicit relative widths summing below 1.0 (e.g. Pandoc grid
            // tables inside a narrow two-column layout) can leave columns
            // narrower than their unbreakable numeric tokens even when the
            // available width fits every column's minimum comfortably.
            for (w, &m) in out.iter_mut().zip(&min_req) {
                if *w < m {
                    *w = m;
                }
            }
            let new_total: f64 = out.iter().sum();
            if new_total > available + 0.5 {
                let excess = new_total - available;
                let surplus: f64 = out
                    .iter()
                    .zip(&min_req)
                    .map(|(w, m)| (w - m).max(0.0))
                    .sum();
                if surplus > 0.5 {
                    let take_ratio = (excess / surplus).min(1.0);
                    for (w, &m) in out.iter_mut().zip(&min_req) {
                        if *w > m {
                            *w -= (*w - m) * take_ratio;
                        }
                    }
                }
            }
        }
        return out;
    }
    let natural: Vec<f64> = natural.iter().map(|width| width + padding).collect();
    let minimum: Vec<f64> = minimum
        .iter()
        .zip(&natural)
        .map(|(width, limit)| (width + padding).min(*limit))
        .collect();
    let natural_total: f64 = natural.iter().sum();
    let minimum_total: f64 = minimum.iter().sum();
    if natural_total <= available {
        let extra = available - natural_total;
        return natural
            .iter()
            .map(|width| width + extra * width / natural_total)
            .collect();
    }
    if minimum_total <= available {
        let extra = available - minimum_total;
        let spread: f64 = natural.iter().zip(&minimum).map(|(n, m)| n - m).sum();
        return natural
            .iter()
            .zip(&minimum)
            .map(|(n, m)| {
                if spread > 0.0 {
                    m + extra * (n - m) / spread
                } else {
                    m + extra / columns as f64
                }
            })
            .collect();
    }
    minimum
        .iter()
        .map(|width| available * width / minimum_total)
        .collect()
}
