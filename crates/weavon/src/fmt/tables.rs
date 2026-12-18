//! Keeps the tables of a document as pipe tables or as their grid table source.

use std::collections::HashMap;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText;

use weavon_ast::source::NodePath;
use weavon_ast::walk::{walk_blocks_mut, walk_inlines_mut};
use weavon_ast::{Block, ColWidth, Format, Inline, Meta, Pandoc, Table};
use weavon_core::{
    Context, Error, ReaderOptions, ReferenceLocation, Result, WrapOption, WriterOptions,
};

use super::{child_context, normalized};

fn is_pipe_table_compatible(table: &Table) -> bool {
    if table.col_specs.is_empty() || table.head.rows.len() > 1 || !table.foot.rows.is_empty() {
        return false;
    }
    let cols = table.col_specs.len();
    let rows = table.head.rows.iter().chain(
        table
            .bodies
            .iter()
            .flat_map(|body| body.head.iter().chain(&body.body)),
    );
    for row in rows {
        if row.cells.len() != cols {
            return false;
        }
        for cell in &row.cells {
            if cell.row_span > 1 || cell.col_span > 1 {
                return false;
            }
            let simple = matches!(
                cell.content.as_slice(),
                [] | [Block::Plain(_) | Block::Para(_)]
            );
            if !simple {
                return false;
            }
        }
    }
    true
}

fn is_grid_table_source(slice: &str) -> bool {
    slice.lines().any(|line| {
        let trimmed = line.trim_start_matches([' ', '\t', '>']).trim_end();
        trimmed.len() >= 3
            && trimmed.starts_with('+')
            && trimmed.ends_with('+')
            && trimmed
                .at(1..trimmed.len() - 1)
                .bytes()
                .all(|b| matches!(b, b'-' | b'=' | b'+' | b':'))
    })
}

fn is_pipe_table_source(slice: &str) -> bool {
    !is_grid_table_source(slice)
        && slice.lines().any(|line| {
            let trimmed = line.trim_start_matches([' ', '\t', '>']).trim_end();
            trimmed.contains('|')
                && trimmed.contains('-')
                && trimmed
                    .bytes()
                    .all(|b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'))
        })
}

#[inline(never)]
fn walk_blocks_with_paths(
    blocks: &mut [Block],
    path: &mut Vec<u32>,
    quote_depth: usize,
    f: &mut dyn FnMut(&NodePath, usize, &mut Block),
) {
    for (idx, block) in blocks.iter_mut().enumerate() {
        let Ok(i) = u32::try_from(idx) else {
            continue;
        };
        path.push(i);
        let node_path = NodePath::from_indices(path.iter().copied());
        f(&node_path, quote_depth, block);
        match block {
            Block::BlockQuote(children) => {
                walk_blocks_with_paths(children, path, quote_depth + 1, f);
            }
            Block::Div(b) => walk_blocks_with_paths(&mut b.1, path, quote_depth, f),
            Block::BulletList(items) => {
                for (item_idx, item) in items.iter_mut().enumerate() {
                    if let Ok(ii) = u32::try_from(item_idx) {
                        path.push(ii);
                        walk_blocks_with_paths(item, path, quote_depth, f);
                        path.pop();
                    }
                }
            }
            Block::OrderedList(b) => {
                for (item_idx, item) in b.1.iter_mut().enumerate() {
                    if let Ok(ii) = u32::try_from(item_idx) {
                        path.push(ii);
                        walk_blocks_with_paths(item, path, quote_depth, f);
                        path.pop();
                    }
                }
            }
            Block::DefinitionList(items) => {
                for (item_idx, (_, defs)) in items.iter_mut().enumerate() {
                    if let Ok(ii) = u32::try_from(item_idx) {
                        path.push(ii);
                        for (def_idx, def) in defs.iter_mut().enumerate() {
                            if let Ok(di) = u32::try_from(def_idx + 1) {
                                path.push(di);
                                walk_blocks_with_paths(def, path, quote_depth, f);
                                path.pop();
                            }
                        }
                        path.pop();
                    }
                }
            }
            Block::Figure(b) => {
                for (child_idx, child) in b.2.iter_mut().enumerate() {
                    if let Ok(ci) = u32::try_from(child_idx + 1) {
                        path.push(ci);
                        let child_path = NodePath::from_indices(path.iter().copied());
                        f(&child_path, quote_depth, child);
                        path.pop();
                    }
                }
            }
            _ => {}
        }
        path.pop();
    }
}

fn strip_blockquote_markers(mut line: &str, max_markers: usize) -> &str {
    for _ in 0..max_markers {
        let trimmed = line.trim_start_matches([' ', '\t']);
        let Some(after) = trimmed.strip_prefix('>') else {
            break;
        };
        line = after.strip_prefix(' ').unwrap_or(after);
    }
    line
}

fn strip_grid_table_prefixes(raw: &str, quote_depth: usize) -> String {
    let trimmed = raw.trim_end_matches('\n');
    let mut lines: Vec<&str> = trimmed
        .split('\n')
        .enumerate()
        .map(|(idx, line)| {
            if idx == 0 || quote_depth == 0 {
                line
            } else {
                strip_blockquote_markers(line, quote_depth)
            }
        })
        .collect();
    if lines.len() > 1 {
        let min_indent = lines[1..]
            .iter()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                line.bytes()
                    .take_while(|b| matches!(b, b' ' | b'\t'))
                    .count()
            })
            .min()
            .unwrap_or(0);
        if min_indent > 0 {
            for line in &mut lines[1..] {
                if line.len() >= min_indent {
                    *line = line.at(min_indent..);
                }
            }
        }
    }
    lines.join("\n")
}

pub(super) fn collect_tables_in_order(blocks: &[Block]) -> Vec<Block> {
    fn visit(blocks: &[Block], out: &mut Vec<Block>) {
        for block in blocks {
            match block {
                Block::Table(_) => out.push(block.clone()),
                Block::BlockQuote(children) => visit(children, out),
                Block::Div(b) => visit(&b.1, out),
                Block::BulletList(items) => {
                    for item in items {
                        visit(item, out);
                    }
                }
                Block::OrderedList(b) => {
                    for item in &b.1 {
                        visit(item, out);
                    }
                }
                Block::DefinitionList(items) => {
                    for (_, defs) in items {
                        for def in defs {
                            visit(def, out);
                        }
                    }
                }
                Block::Figure(b) => visit(&b.2, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    visit(blocks, &mut out);
    out
}

fn clear_doc_table_widths(mut doc: Pandoc) -> Pandoc {
    walk_blocks_mut(&mut doc, |block| {
        if let Block::Table(table) = block {
            for spec in &mut table.col_specs {
                spec.width = ColWidth::ColWidthDefault;
            }
        }
    });
    doc
}

fn block_has_note(block: &Block) -> bool {
    let mut found = false;
    let mut doc = Pandoc {
        meta: Meta::default(),
        blocks: vec![block.clone()],
    };
    walk_inlines_mut(&mut doc, |inline| {
        if matches!(inline, Inline::Note(_)) {
            found = true;
        }
    });
    found
}

fn extract_reference_link_defs(markdown: &str) -> Vec<(String, String)> {
    let mut defs = Vec::new();
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix('[')
            && let Some((label, target)) = rest.split_once("]:")
            && !label.is_empty()
            && !label.starts_with('^')
            && !label.contains(['[', ']'])
        {
            defs.push((label.to_ascii_lowercase(), target.trim().to_owned()));
        }
    }
    defs
}

pub(super) fn prefer_pipe_tables(
    doc: &mut Pandoc,
    original_tables: &[Block],
    body_source: &str,
    body_spans: &weavon_core::SpanTable,
    writer_options: &WriterOptions,
    reader_options: &ReaderOptions,
    context: &Context,
) -> Result<Vec<usize>> {
    let mut pass = PipeTablePass {
        original_tables,
        body_source,
        body_spans,
        writer_options,
        reader_options,
        context,
        rebalanced: Vec::new(),
        used_ref_defs: HashMap::new(),
        table_ordinal: 0,
    };
    let mut failure = None;
    let mut path = Vec::new();
    walk_blocks_with_paths(
        &mut doc.blocks,
        &mut path,
        0,
        &mut |node_path, quote_depth, block| {
            if failure.is_none()
                && let Err(err) = pass.visit_table(node_path, quote_depth, block)
            {
                failure = Some(err);
            }
        },
    );
    match failure {
        Some(err) => Err(err),
        None => Ok(pass.rebalanced),
    }
}

struct PipeTablePass<'a> {
    original_tables: &'a [Block],
    body_source: &'a str,
    body_spans: &'a weavon_core::SpanTable,
    writer_options: &'a WriterOptions,
    reader_options: &'a ReaderOptions,
    context: &'a Context,
    rebalanced: Vec<usize>,
    used_ref_defs: HashMap<String, String>,
    table_ordinal: usize,
}

impl PipeTablePass<'_> {
    fn write(&self, doc: &Pandoc, options: &WriterOptions) -> Result<weavon_ast::Text> {
        let mut trial = child_context(self.context);
        weavon_markdown_writer::write_round_trip_markdown(doc, options, &mut trial)
    }

    fn reads_as(&self, text: &str, matches: impl Fn(Pandoc) -> bool) -> Result<bool> {
        let mut read_ctx = child_context(self.context);
        match weavon_markdown::read_markdown(text, "", self.reader_options, &mut read_ctx) {
            Ok(parsed) => Ok(matches(parsed)),
            Err(err @ (Error::Cancelled | Error::Timeout)) => Err(err),
            Err(_) => Ok(false),
        }
    }

    fn visit_table(
        &mut self,
        node_path: &NodePath,
        quote_depth: usize,
        block: &mut Block,
    ) -> Result<()> {
        let Block::Table(table) = block else {
            return Ok(());
        };
        let current_ordinal = self.table_ordinal;
        self.table_ordinal += 1;
        let (source, spans) = (self.body_source, self.body_spans);
        let slice = spans.get(node_path).and_then(|span| span.slice(source));
        if slice.is_some_and(is_pipe_table_source) && is_pipe_table_compatible(table) {
            for spec in &mut table.col_specs {
                spec.width = ColWidth::ColWidthDefault;
            }
            return Ok(());
        }
        // Preserve explicit grid tables verbatim when the writer's column width
        // or wrapping would alter their explicit column widths or soft breaks.
        match slice.filter(|s| is_grid_table_source(s)) {
            Some(raw) => self.preserve_grid_source(raw, quote_depth, current_ordinal, block),
            None => Ok(()),
        }
    }

    fn preserve_grid_source(
        &mut self,
        raw: &str,
        quote_depth: usize,
        ordinal: usize,
        block: &mut Block,
    ) -> Result<()> {
        let orig_block = self
            .original_tables
            .get(ordinal)
            .cloned()
            .unwrap_or_else(|| block.clone());
        let sub = Pandoc {
            meta: Meta::default(),
            blocks: vec![block.clone()],
        };
        let written = self.write(&sub, self.writer_options)?;
        let normalize_breaks = self.writer_options.wrap_text != WrapOption::WrapPreserve;
        let expected = normalized(
            Pandoc {
                meta: Meta::default(),
                blocks: vec![orig_block],
            },
            normalize_breaks,
        );
        let matches = |parsed| normalized(parsed, normalize_breaks) == expected;
        if self.reads_as(&written, matches)? {
            return Ok(());
        }
        let preserved = strip_grid_table_prefixes(raw, quote_depth);
        if self.reads_as(&preserved, matches)? {
            *block = Block::raw_block(Format::new("markdown"), preserved.into_text());
            return Ok(());
        }
        // Raw preservation failed (for example, the table contains
        // footnotes or reference links defined outside the table).
        // First try writing the grid table with local reference
        // links so explicit column widths stay exact.
        if !block_has_note(block) && self.keep_with_reference_links(&sub, matches, block)? {
            return Ok(());
        }
        self.rebalance(expected, normalize_breaks, ordinal, block)
    }

    fn keep_with_reference_links(
        &mut self,
        sub: &Pandoc,
        matches: impl Fn(Pandoc) -> bool,
        block: &mut Block,
    ) -> Result<bool> {
        let mut ref_opts = self.writer_options.clone();
        ref_opts.reference_links = true;
        ref_opts.reference_location = ReferenceLocation::EndOfBlock;
        let ref_written = self.write(sub, &ref_opts)?;
        let defs = extract_reference_link_defs(&ref_written);
        let no_collision = defs.iter().all(|(label, target)| {
            self.used_ref_defs
                .get(label)
                .is_none_or(|existing| existing == target)
        });
        if !no_collision || !self.reads_as(&ref_written, matches)? {
            return Ok(false);
        }
        for (label, target) in defs {
            self.used_ref_defs.insert(label, target);
        }
        *block = Block::raw_block(
            Format::new("markdown"),
            ref_written.trim_end_matches('\n').into_text(),
        );
        Ok(true)
    }

    /// The fallback when local reference links still cannot keep the
    /// original widths (for example, footnotes or long unbreakable code
    /// lines): rebalance to natural widths and verify exact AST equivalence
    /// modulo widths.
    fn rebalance(
        &mut self,
        expected: Pandoc,
        normalize_breaks: bool,
        ordinal: usize,
        block: &mut Block,
    ) -> Result<()> {
        let mut default_block = block.clone();
        if let Block::Table(default_table) = &mut default_block {
            for spec in &mut default_table.col_specs {
                spec.width = ColWidth::ColWidthDefault;
            }
        }
        let default_sub = Pandoc {
            meta: Meta::default(),
            blocks: vec![default_block],
        };
        let default_written = self.write(&default_sub, self.writer_options)?;
        let expected_no_widths = clear_doc_table_widths(expected);
        let matches = |parsed| {
            clear_doc_table_widths(normalized(parsed, normalize_breaks)) == expected_no_widths
        };
        if self.reads_as(&default_written, matches)? {
            if let Block::Table(table) = block {
                for spec in &mut table.col_specs {
                    spec.width = ColWidth::ColWidthDefault;
                }
            }
            self.rebalanced.push(ordinal);
            return Ok(());
        }
        if block_has_note(block) {
            return Ok(());
        }
        // Under `wrap=preserve`, widening the column budget for
        // this grid table prevents spurious line wrapping of
        // expanded inline links alongside wide code blocks.
        let mut wide_opts = self.writer_options.clone();
        wide_opts.columns = wide_opts.columns.max(10_000);
        let wide_written = self.write(&default_sub, &wide_opts)?;
        if self.reads_as(&wide_written, matches)? {
            *block = Block::raw_block(
                Format::new("markdown"),
                wide_written.trim_end_matches('\n').into_text(),
            );
            self.rebalanced.push(ordinal);
        }
        Ok(())
    }
}
/// Normalizes cosmetic column widths on tables that came from Markdown pipe
/// tables, while keeping explicit grid-table column widths intact.
pub(super) fn normalize_pipe_table_widths(
    doc: &mut Pandoc,
    spans: &weavon_core::SpanTable,
    source: &str,
) {
    let mut path = Vec::new();
    walk_blocks_with_paths(&mut doc.blocks, &mut path, 0, &mut |node_path, _, block| {
        if let Block::Table(table) = block
            && is_pipe_table_compatible(table)
            && spans
                .get(node_path)
                .and_then(|span| span.slice(source))
                .is_some_and(is_pipe_table_source)
        {
            for spec in &mut table.col_specs {
                spec.width = ColWidth::ColWidthDefault;
            }
        }
    });
}

/// Normalizes column widths on grid tables whose widths were explicitly
/// rebalanced to fit code blocks, footnotes, or expanded reference links.
pub(super) fn normalize_rebalanced_table_widths(doc: &mut Pandoc, rebalanced: &[usize]) {
    let mut table_ordinal = 0usize;
    let mut path = Vec::new();
    walk_blocks_with_paths(&mut doc.blocks, &mut path, 0, &mut |_, _, block| {
        if let Block::Table(table) = block {
            if rebalanced.contains(&table_ordinal) {
                for spec in &mut table.col_specs {
                    spec.width = ColWidth::ColWidthDefault;
                }
            }
            table_ordinal += 1;
        }
    });
}
