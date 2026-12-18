//! Splits a block that is over the token limit into smaller parts.

use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Block, Table};
use weavon_core::shared::IntoText;
use weavon_core::{Context, Error, Result};

use super::tokens::{TokenCounter, estimate_tokens, grapheme_clusters, grapheme_offsets};
use super::{ChunkOptions, render};

/// The smallest token estimate of a text that is not empty
/// (`estimate_tokens("a")`). A smaller limit cannot make smaller parts.
pub(super) const MIN_TOKENS: usize = 2;

/// Returns the largest overlap of a chunk: at most half of `max_tokens`.
pub(super) fn overlap_limit(options: &ChunkOptions, max_tokens: usize) -> usize {
    options.overlap_tokens.min(max_tokens / 2)
}

/// Splits `text` on grapheme-cluster boundaries into parts with at most
/// `max_tokens` each, for a word, spaceless script run, or code line larger
/// than `max_tokens`. Complete inline Markdown links/images that fit within
/// `max_tokens` are kept intact rather than sliced mid-link.
#[cfg(all(test, feature = "format-markdown"))]
pub(super) fn split_chars(text: &str, max_tokens: usize) -> Vec<String> {
    split_chars_with_atomic(text, max_tokens, max_tokens)
}

fn split_chars_with_atomic(text: &str, max_tokens: usize, atomic_max_tokens: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut counter = TokenCounter::default();
    let offsets = markdown_safe_grapheme_offsets(text);
    for (idx, &start) in offsets.iter().enumerate() {
        let end = offsets.get(idx + 1).copied().unwrap_or(text.len());
        let Some(unit) = text.get(start..end) else {
            continue;
        };
        if is_atomic_markdown_link(unit) && estimate_tokens(unit) <= atomic_max_tokens {
            let mut next_counter = counter;
            for cluster in grapheme_clusters(unit) {
                next_counter.push(cluster);
            }
            if !current.is_empty() && next_counter.tokens() > max_tokens {
                parts.push(std::mem::take(&mut current));
                counter = TokenCounter::default();
                for cluster in grapheme_clusters(unit) {
                    counter.push(cluster);
                }
            } else {
                counter = next_counter;
            }
            current.push_str(unit);
            continue;
        }
        for cluster in grapheme_clusters(unit) {
            let mut next_counter = counter;
            next_counter.push(cluster);
            if !current.is_empty() && next_counter.tokens() > max_tokens {
                parts.push(std::mem::take(&mut current));
                counter = TokenCounter::default();
                counter.push(cluster);
            } else {
                counter = next_counter;
            }
            current.push_str(cluster);
            if weavon_ast::is_name!(cluster, "。" | "！" | "？" | "；")
                && counter.tokens().saturating_mul(3) >= max_tokens.saturating_mul(2)
            {
                parts.push(std::mem::take(&mut current));
                counter = TokenCounter::default();
            }
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

fn split_code_line(
    line: &str,
    max_tokens: usize,
    render_code: &impl Fn(&str, &mut Context) -> Result<String>,
    context: &mut Context,
) -> Result<Vec<String>> {
    let cluster_offsets = grapheme_offsets(line);
    if cluster_offsets.is_empty() {
        return Ok(vec![render_code("", context)?]);
    }
    let total_clusters = cluster_offsets.len();
    let byte_end = |cluster_idx: usize| {
        cluster_offsets
            .get(cluster_idx)
            .copied()
            .unwrap_or(line.len())
    };
    let mut parts = Vec::new();
    let mut start_cluster = 0;
    // `estimate_tokens` is at least `clusters / 8`, so capping the initial search
    // window keeps splitting `O(N log B)` instead of `O(N^2)` on long lines.
    let initial_cap = max_tokens.saturating_mul(8).max(1);
    while start_cluster < total_clusters {
        let start_byte = cluster_offsets
            .get(start_cluster)
            .copied()
            .unwrap_or(line.len());
        let remaining = total_clusters - start_cluster;
        let mut lo = 1usize;
        let mut hi = remaining.min(initial_cap);
        let mut best_len = 1usize;
        let mut best_rendered = None;
        while hi < remaining {
            let end_byte = byte_end(start_cluster + hi);
            let rendered = render_code(line.at(start_byte..end_byte), context)?;
            if estimate_tokens(&rendered) <= max_tokens {
                best_len = hi;
                best_rendered = Some(rendered);
                lo = hi + 1;
                hi = remaining.min(hi.saturating_mul(2));
            } else {
                hi -= 1;
                break;
            }
        }
        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            let end_byte = byte_end(start_cluster + mid);
            let rendered = render_code(line.at(start_byte..end_byte), context)?;
            if estimate_tokens(&rendered) <= max_tokens {
                best_len = mid;
                best_rendered = Some(rendered);
                lo = mid + 1;
            } else {
                hi = mid - 1;
            }
        }
        let rendered = match best_rendered {
            Some(rendered) => rendered,
            None => {
                let end_byte = byte_end(start_cluster + 1);
                render_code(line.at(start_byte..end_byte), context)?
            }
        };
        parts.push(rendered);
        start_cluster += best_len;
    }
    Ok(parts)
}

pub(super) fn split_code(
    attr: &Attr,
    code: &str,
    max_tokens: usize,
    context: &mut Context,
) -> Result<Vec<String>> {
    let render_code = |body: &str, context: &mut Context| {
        render(
            vec![Block::code_block(attr.clone(), body.into_text())],
            context,
        )
    };
    let mut parts = Vec::new();
    let mut lines: Vec<&str> = Vec::new();
    for line in code.lines() {
        let single = render_code(line, context)?;
        if estimate_tokens(&single) > max_tokens {
            if !lines.is_empty() {
                parts.push(render_code(&lines.join("\n"), context)?);
                lines.clear();
            }
            parts.extend(split_code_line(line, max_tokens, &render_code, context)?);
            continue;
        }
        if !lines.is_empty() {
            let mut candidate = lines.join("\n");
            candidate.push('\n');
            candidate.push_str(line);
            let rendered_candidate = render_code(&candidate, context)?;
            if estimate_tokens(&rendered_candidate) > max_tokens {
                parts.push(render_code(&lines.join("\n"), context)?);
                lines.clear();
            }
        }
        lines.push(line);
    }
    if !lines.is_empty() {
        parts.push(render_code(&lines.join("\n"), context)?);
    }
    Ok(parts)
}

pub(super) fn split_table(
    table: &Table,
    max_tokens: usize,
    context: &mut Context,
) -> Result<Vec<String>> {
    let rows: Vec<_> = table
        .bodies
        .iter()
        .flat_map(|body| body.head.iter().chain(body.body.iter()))
        .collect();
    let mut parts = Vec::new();
    let mut group: Vec<weavon_ast::Row> = Vec::new();
    let render_group = |group: Vec<weavon_ast::Row>, context: &mut Context| {
        let mut part = table.clone();
        part.caption = weavon_ast::Caption::default();
        part.foot = weavon_ast::TableFoot::default();
        let mut body = table.bodies.first().cloned().unwrap_or_default();
        body.head.clear();
        body.body = group;
        part.bodies = vec![body];
        render(vec![Block::Table(Box::new(part))], context)
    };
    let push_group = |group: Vec<weavon_ast::Row>,
                      parts: &mut Vec<String>,
                      context: &mut Context|
     -> Result<()> {
        if group.is_empty() {
            return Ok(());
        }
        let rendered = render_group(group.clone(), context)?;
        if estimate_tokens(&rendered) <= max_tokens {
            parts.push(rendered);
        } else {
            parts.extend(split_oversized_table_group(
                table, &group, &rendered, max_tokens, context,
            )?);
        }
        Ok(())
    };
    for row in rows {
        group.push(row.clone());
        if group.len() > 1 {
            let text = render_group(group.clone(), context)?;
            if estimate_tokens(&text) > max_tokens {
                let last = group.pop();
                push_group(std::mem::take(&mut group), &mut parts, context)?;
                group.extend(last);
            }
        }
    }
    push_group(group, &mut parts, context)?;
    Ok(parts)
}

#[cfg(all(test, feature = "format-markdown"))]
pub(super) fn is_pipe_separator_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with('|')
        && trimmed.ends_with('|')
        && trimmed.contains('-')
        && trimmed
            .bytes()
            .all(|b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'))
}

fn format_pipe_row(cells: &[String]) -> String {
    let mut out = String::from("| ");
    for (idx, cell) in cells.iter().enumerate() {
        if idx > 0 {
            out.push_str(" | ");
        }
        out.push_str(cell);
    }
    out.push_str(" |");
    out
}

fn format_pipe_separator(cols: usize) -> String {
    let dashes = vec!["---".to_owned(); cols];
    format_pipe_row(&dashes)
}

fn escape_unescaped_pipes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut backslashes = 0usize;
    for ch in text.chars() {
        if ch == '\\' {
            backslashes += 1;
            out.push(ch);
        } else if ch == '|' {
            if backslashes.is_multiple_of(2) {
                out.push('\\');
            }
            out.push('|');
            backslashes = 0;
        } else {
            backslashes = 0;
            out.push(ch);
        }
    }
    out
}

fn render_cell_inline(cell: &weavon_ast::Cell, context: &mut Context) -> Result<String> {
    if cell.content.is_empty() {
        return Ok(String::new());
    }
    let rendered = render(cell.content.clone(), context)?;
    let collapsed = rendered
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    Ok(escape_unescaped_pipes(&collapsed))
}

fn split_lines_preserving_breaks(rendered: &str, max_tokens: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    for line in rendered.lines() {
        if estimate_tokens(line) > max_tokens {
            if !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
            parts.extend(split_words(line, max_tokens, max_tokens));
            continue;
        }
        if !current.is_empty() {
            let mut candidate = current.clone();
            candidate.push('\n');
            candidate.push_str(line);
            if estimate_tokens(&candidate) > max_tokens {
                parts.push(std::mem::take(&mut current));
            }
        }
        if !current.is_empty() {
            current.push('\n');
        }
        current.push_str(line);
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

/// Splits an oversized table group while preserving header and row structure
/// instead of collapsing table newlines with `split_words`.
fn split_oversized_table_group(
    table: &Table,
    group: &[weavon_ast::Row],
    rendered: &str,
    max_tokens: usize,
    context: &mut Context,
) -> Result<Vec<String>> {
    let mut headers = Vec::new();
    if let Some(head_row) = table.head.rows.first() {
        for cell in &head_row.cells {
            headers.push(render_cell_inline(cell, context)?);
        }
    }
    let mut parsed_rows = Vec::with_capacity(group.len());
    for row in group {
        let mut cells = Vec::with_capacity(row.cells.len());
        for cell in &row.cells {
            cells.push(render_cell_inline(cell, context)?);
        }
        parsed_rows.push(cells);
    }
    let col_count = headers
        .len()
        .max(parsed_rows.iter().map(Vec::len).max().unwrap_or(0));
    if col_count == 0 || headers.is_empty() {
        return Ok(split_lines_preserving_breaks(rendered, max_tokens));
    }
    headers.resize(col_count, String::new());
    let header_block = weavon_ast::join_text!(
        format_pipe_row(&headers),
        "\n",
        format_pipe_separator(col_count)
    );
    let with_header = |cells: &[String]| format!("{header_block}\n{}", format_pipe_row(cells));
    let mut probe = vec![String::new(); col_count];
    probe.at_mut(0).push('a');
    if estimate_tokens(&with_header(&probe)) > max_tokens {
        return Ok(split_lines_preserving_breaks(rendered, max_tokens));
    }

    let byte_limit = usize::try_from(context.limits.max_output_size).unwrap_or(usize::MAX);
    let mut total_bytes = 0usize;
    let mut parts = Vec::new();
    let push_part = |part: String,
                     parts: &mut Vec<String>,
                     total_bytes: &mut usize,
                     context: &Context|
     -> Result<()> {
        context.check_deadline()?;
        *total_bytes = total_bytes.saturating_add(part.len());
        if *total_bytes > byte_limit {
            return Err(Error::App(
                weavon_ast::join_text!(
                    "The chunks exceed the output limit of ",
                    byte_limit,
                    " bytes."
                )
                .into_text(),
            ));
        }
        parts.push(part);
        Ok(())
    };
    for mut row_cells in parsed_rows {
        row_cells.resize(col_count, String::new());
        let mut current = vec![String::new(); col_count];
        let mut has_content = false;
        let flush = |current: &mut Vec<String>,
                     has_content: &mut bool,
                     parts: &mut Vec<String>,
                     total_bytes: &mut usize,
                     context: &Context|
         -> Result<()> {
            if *has_content {
                push_part(with_header(current), parts, total_bytes, context)?;
                for cell in current.iter_mut() {
                    cell.clear();
                }
                *has_content = false;
            }
            Ok(())
        };
        for (col_idx, cell_text) in row_cells.into_iter().enumerate() {
            let units = markdown_units(&cell_text);
            for unit in units {
                let prev_len = current.at(col_idx).len();
                if prev_len > 0 {
                    current.at_mut(col_idx).push(' ');
                }
                current.at_mut(col_idx).push_str(unit);
                if estimate_tokens(&with_header(&current)) <= max_tokens {
                    has_content = true;
                    continue;
                }
                current.at_mut(col_idx).truncate_at(prev_len);
                flush(
                    &mut current,
                    &mut has_content,
                    &mut parts,
                    &mut total_bytes,
                    context,
                )?;
                current.at_mut(col_idx).push_str(unit);
                if estimate_tokens(&with_header(&current)) <= max_tokens {
                    has_content = true;
                    continue;
                }
                current.at_mut(col_idx).clear();
                // Split a single oversized token across continuation pipe rows
                // on grapheme-cluster boundaries.
                for cluster in grapheme_clusters(unit) {
                    let before = current.at(col_idx).len();
                    current.at_mut(col_idx).push_str(cluster);
                    if before > 0 && estimate_tokens(&with_header(&current)) > max_tokens {
                        current.at_mut(col_idx).truncate_at(before);
                        has_content = true;
                        flush(
                            &mut current,
                            &mut has_content,
                            &mut parts,
                            &mut total_bytes,
                            context,
                        )?;
                        current.at_mut(col_idx).push_str(cluster);
                    }
                    has_content = true;
                }
            }
        }
        if has_content {
            flush(
                &mut current,
                &mut has_content,
                &mut parts,
                &mut total_bytes,
                context,
            )?;
        } else {
            push_part(with_header(&current), &mut parts, &mut total_bytes, context)?;
        }
    }
    Ok(parts)
}

/// Tokenizes Markdown into whitespace-separated units while keeping complete
/// inline `[label](url)` links and `![alt](url)` images intact as single units.
pub(super) fn markdown_units(text: &str) -> Vec<&str> {
    let mut units = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && text.at(i..).starts_with(char::is_whitespace) {
            i += text.at(i..).chars().next().map_or(1, char::len_utf8);
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && !text.at(i..).starts_with(char::is_whitespace) {
            if bytes[i] == b'['
                && let Some(link_end) = match_markdown_link(text, i)
            {
                i = link_end;
                continue;
            }
            i += text.at(i..).chars().next().map_or(1, char::len_utf8);
        }
        if i > start {
            units.push(text.at(start..i));
        }
    }
    units
}

fn match_markdown_link(text: &str, open_bracket: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.get(open_bracket) != Some(&b'[') {
        return None;
    }
    let mut depth = 0usize;
    let mut i = open_bracket;
    let mut escaped = false;
    let mut close_bracket = None;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if b == b'[' {
            depth += 1;
        } else if b == b']' {
            depth -= 1;
            if depth == 0 {
                close_bracket = Some(i);
                break;
            }
        } else if b == b'\n' {
            return None;
        }
        i += 1;
    }
    let close_bracket = close_bracket?;
    if bytes.get(close_bracket + 1) != Some(&b'(') {
        return None;
    }
    let mut paren_depth = 0usize;
    let mut j = close_bracket + 1;
    escaped = false;
    while j < bytes.len() {
        let b = bytes[j];
        if escaped {
            escaped = false;
            j += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            j += 1;
            continue;
        }
        if b == b'(' {
            paren_depth += 1;
        } else if b == b')' {
            paren_depth -= 1;
            if paren_depth == 0 {
                return Some(j + 1);
            }
        } else if b == b'\n' {
            return None;
        }
        j += 1;
    }
    None
}

pub(super) fn is_atomic_markdown_link(unit: &str) -> bool {
    let bracket = usize::from(unit.starts_with("!["));
    match_markdown_link(unit, bracket).is_some_and(|end| end == unit.len())
}

fn markdown_safe_grapheme_offsets(text: &str) -> Vec<usize> {
    let mut offsets = Vec::new();
    let bytes = text.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() {
        offsets.push(pos);
        if bytes[pos] == b'!'
            && bytes.get(pos + 1) == Some(&b'[')
            && let Some(link_end) = match_markdown_link(text, pos + 1)
        {
            pos = link_end;
            continue;
        }
        if bytes[pos] == b'['
            && let Some(link_end) = match_markdown_link(text, pos)
        {
            pos = link_end;
            continue;
        }
        if let Some(cluster) = grapheme_clusters(text.at(pos..)).next() {
            pos += cluster.len();
        } else {
            break;
        }
    }
    offsets
}

pub(super) fn grapheme_suffix_within_tokens(text: &str, max_tokens: usize) -> &str {
    let offsets = markdown_safe_grapheme_offsets(text);
    if offsets.is_empty() || max_tokens == 0 {
        return "";
    }
    let mut lo = 0usize;
    let mut hi = offsets.len();
    let mut best = None;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let byte_start = offsets.get(mid).copied().unwrap_or(text.len());
        let suffix = text.get(byte_start..).unwrap_or("");
        if estimate_tokens(suffix) <= max_tokens {
            best = Some(byte_start);
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    best.and_then(|start| text.get(start..)).unwrap_or("")
}

pub(super) fn split_words(text: &str, target_tokens: usize, unit_max_tokens: usize) -> Vec<String> {
    let target_tokens = target_tokens.max(MIN_TOKENS);
    let unit_max_tokens = unit_max_tokens.max(target_tokens);
    let mut parts = Vec::new();
    let mut current = String::new();
    let words = markdown_units(text).into_iter().flat_map(|unit| {
        if estimate_tokens(unit) > unit_max_tokens {
            split_chars_with_atomic(unit, target_tokens, unit_max_tokens)
                .into_iter()
                .enumerate()
                .map(|(idx, fragment)| (idx == 0, fragment))
                .collect()
        } else {
            vec![(true, unit.to_owned())]
        }
    });
    for (spaced, word) in words {
        let word = word.as_str();
        let candidate = if current.is_empty() {
            word.to_owned()
        } else if spaced {
            weavon_ast::join_text!(current, " ", word)
        } else {
            weavon_ast::join_text!(current, word)
        };
        if !current.is_empty() && estimate_tokens(&candidate) > target_tokens {
            parts.push(std::mem::take(&mut current));
            current = word.to_owned();
        } else {
            current = candidate;
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}
