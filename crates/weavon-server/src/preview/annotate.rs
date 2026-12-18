use std::collections::VecDeque;
use weavon_ast::slicing::SliceExt as _;

use weavon::SpanTable;
use weavon::ast::source::{LineIndex, NodePath, SourceSpan};
use weavon::ast::{Attr, Block, Caption, Inline, Pandoc, Table};
use weavon_core::FormatId;

use super::SourceMapEntry;

/// Converts a byte [`SourceSpan`] to an inclusive 1-based `(start_line, end_line)`
/// range in `source`, trimming trailing line breaks so a block ending with `\n`
/// does not spill onto the next line.
fn span_lines(index: &LineIndex, source: &str, span: SourceSpan) -> (u32, u32) {
    let bytes = source.as_bytes();
    let start = (span.start as usize).min(bytes.len());
    let mut end = (span.end as usize).min(bytes.len()).max(start);
    while end > start && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    let end_probe = if end > start { end - 1 } else { start };
    let start_line = index
        .line_col(source, u32::try_from(start).unwrap_or(u32::MAX))
        .map_or(1, |lc| lc.line);
    let end_line = index
        .line_col(source, u32::try_from(end_probe).unwrap_or(u32::MAX))
        .map_or(start_line, |lc| lc.line)
        .max(start_line);
    (start_line, end_line)
}

/// Resolves the tightest [`SourceSpan`] for a node path: direct hit first,
/// else the covering span of its child blocks, else its nearest ancestor span.
fn resolve_node_span(spans: &SpanTable, path: &NodePath, children: &[Block]) -> Option<SourceSpan> {
    if let Some(span) = spans.get(path) {
        return Some(span);
    }
    let mut covered: Option<SourceSpan> = None;
    for (i, _) in children.iter().enumerate() {
        if let Ok(idx) = u32::try_from(i)
            && let Some(span) = spans.get(&path.child(idx))
        {
            covered = Some(match covered {
                Some(acc) => acc.cover(span),
                None => span,
            });
        }
    }
    covered.or_else(|| spans.get_or_ancestor(path))
}

#[derive(Debug, Clone)]
struct BlockAnnotation {
    start_line: u32,
    end_line: u32,
}

#[derive(Default)]
struct AnnotationQueues {
    headings: VecDeque<BlockAnnotation>,
    paras: VecDeque<BlockAnnotation>,
    items: VecDeque<BlockAnnotation>,
    blockquotes: VecDeque<BlockAnnotation>,
    codeblocks: VecDeque<BlockAnnotation>,
    tables: VecDeque<BlockAnnotation>,
    figures: VecDeque<BlockAnnotation>,
    divs: VecDeque<BlockAnnotation>,
    entries: Vec<SourceMapEntry>,
    next_id: usize,
}

impl AnnotationQueues {
    fn alloc_id(&mut self, attr_id: &str) -> String {
        let idx = self.next_id;
        self.next_id += 1;
        if attr_id.is_empty() {
            weavon_ast::join_text!("wv-block-", idx)
        } else {
            attr_id.to_owned()
        }
    }

    fn record_entry(
        &mut self,
        attr_id: &str,
        kind: &'static str,
        tag: &'static str,
        start_line: u32,
        end_line: u32,
    ) {
        let id = self.alloc_id(attr_id);
        self.entries.push(SourceMapEntry {
            id,
            kind,
            tag,
            start_line,
            end_line,
        });
    }
}

fn para_renders_html(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::RawInline(b) => {
            let fmt = b.0.as_str();
            fmt.eq_ignore_ascii_case(FormatId::Html.as_str())
                || fmt.eq_ignore_ascii_case(FormatId::Html5.as_str())
                || fmt.eq_ignore_ascii_case(FormatId::Html4.as_str())
        }
        _ => true,
    })
}

fn heading_tag(level: i64) -> &'static str {
    match level.clamp(1, 6) {
        1 => "h1",
        2 => "h2",
        3 => "h3",
        4 => "h4",
        5 => "h5",
        _ => "h6",
    }
}

struct Collector<'a> {
    spans: &'a SpanTable,
    index: &'a LineIndex,
    source: &'a str,
    queues: AnnotationQueues,
}

type Queue = fn(&mut AnnotationQueues) -> &mut VecDeque<BlockAnnotation>;

impl Collector<'_> {
    fn mark(
        &mut self,
        queue: Queue,
        path: &NodePath,
        children: &[Block],
        attr_id: &str,
        kind: &'static str,
        tag: &'static str,
    ) {
        if let Some(span) = resolve_node_span(self.spans, path, children) {
            let (start_line, end_line) = span_lines(self.index, self.source, span);
            queue(&mut self.queues).push_back(BlockAnnotation {
                start_line,
                end_line,
            });
            self.queues
                .record_entry(attr_id, kind, tag, start_line, end_line);
        }
    }

    fn blocks(&mut self, blocks: &[Block], parent_path: &NodePath) {
        for (idx, block) in blocks.iter().enumerate() {
            let Ok(step) = u32::try_from(idx) else {
                continue;
            };
            self.block(block, &parent_path.child(step));
        }
    }

    fn block(&mut self, block: &Block, path: &NodePath) {
        match block {
            Block::Header(b) => {
                let (level, attr, _) = &**b;
                let tag = heading_tag(*level);
                self.mark(|q| &mut q.headings, path, &[], &attr.id, "heading", tag);
            }
            Block::Para(inlines) => {
                if para_renders_html(inlines) {
                    self.mark(|q| &mut q.paras, path, &[], "", "paragraph", "p");
                }
            }
            Block::BulletList(items) => self.list_items(items, path),
            Block::OrderedList(b) => self.list_items(&b.1, path),
            Block::BlockQuote(children) => {
                self.mark(
                    |q| &mut q.blockquotes,
                    path,
                    children,
                    "",
                    "blockquote",
                    "blockquote",
                );
                self.blocks(children, path);
            }
            Block::CodeBlock(b) => {
                let (attr, _) = &**b;
                self.mark(
                    |q| &mut q.codeblocks,
                    path,
                    &[],
                    &attr.id,
                    "code-block",
                    "pre",
                );
            }
            Block::Table(table) => self.table(table, path),
            Block::Figure(b) => self.figure(b, path),
            Block::Div(b) => {
                let (attr, children) = &**b;
                self.mark(|q| &mut q.divs, path, children, &attr.id, "div", "div");
                self.blocks(children, path);
            }
            Block::LineBlock(_) => self.mark(|q| &mut q.divs, path, &[], "", "div", "div"),
            Block::DefinitionList(items) => self.definition_list(items, path),
            Block::Plain(_) | Block::RawBlock(_) | Block::HorizontalRule => {}
        }
    }

    fn list_items(&mut self, items: &[Vec<Block>], path: &NodePath) {
        for (j, item_blocks) in items.iter().enumerate() {
            let Ok(j_u32) = u32::try_from(j) else {
                continue;
            };
            let item_path = path.child(j_u32);
            self.mark(
                |q| &mut q.items,
                &item_path,
                item_blocks,
                "",
                "list-item",
                "li",
            );
            self.blocks(item_blocks, &item_path);
        }
    }

    fn table(&mut self, table: &Table, path: &NodePath) {
        self.mark(
            |q| &mut q.tables,
            path,
            &[],
            &table.attr.id,
            "table",
            "table",
        );
        // Match `NodeRef::children` order: caption at 0, cells at 1..
        self.blocks(&table.caption.long, &path.child(0));
        let rows = table
            .head
            .rows
            .iter()
            .chain(
                table
                    .bodies
                    .iter()
                    .flat_map(|body| body.head.iter().chain(body.body.iter())),
            )
            .chain(table.foot.rows.iter());
        let mut cell_idx: u32 = 1;
        for row in rows {
            for cell in &row.cells {
                self.blocks(&cell.content, &path.child(cell_idx));
                cell_idx = cell_idx.saturating_add(1);
            }
        }
    }

    fn figure(&mut self, figure: &(Attr, Caption, Vec<Block>), path: &NodePath) {
        let (attr, caption, content) = figure;
        self.mark(
            |q| &mut q.figures,
            path,
            content,
            &attr.id,
            "figure",
            "figure",
        );
        // HTML5 renders figure body blocks before `<figcaption>`.
        for (j, child) in content.iter().enumerate() {
            if let Ok(j_u32) = u32::try_from(j + 1)
                && matches!(
                    child,
                    Block::Para(_) | Block::Div(_) | Block::CodeBlock(_) | Block::BlockQuote(_)
                )
            {
                self.block(child, &path.child(j_u32));
            }
        }
        self.blocks(&caption.long, &path.child(0));
    }

    fn definition_list(&mut self, items: &[(Vec<Inline>, Vec<Vec<Block>>)], path: &NodePath) {
        for (j, (_, defs)) in items.iter().enumerate() {
            let Ok(j_u32) = u32::try_from(j) else {
                continue;
            };
            let def_item_path = path.child(j_u32);
            for (k, def_blocks) in defs.iter().enumerate() {
                if let Ok(k_u32) = u32::try_from(k + 1) {
                    self.blocks(def_blocks, &def_item_path.child(k_u32));
                }
            }
        }
    }
}

/// Annotates rendered preview HTML blocks with `data-source-line` and
/// `data-source-line-end` (plus `data-wv-line` on headings) using Track C's
/// [`SpanTable`] and [`LineIndex`], and returns the matching
/// [`SourceMapEntry`] list for `GET /sourcemap`.
pub(super) fn annotate_with_source_map(
    html: &str,
    doc: &Pandoc,
    spans: &SpanTable,
    source: &str,
) -> (String, Vec<SourceMapEntry>) {
    if spans.is_empty() {
        return annotate_headings_fallback(html, source);
    }
    let index = LineIndex::new(source);
    let mut collector = Collector {
        spans,
        index: &index,
        source,
        queues: AnnotationQueues::default(),
    };
    collector.blocks(&doc.blocks, &NodePath::root());
    let mut queues = collector.queues;
    let annotated = inject_source_attributes(html, &mut queues);
    (annotated, queues.entries)
}

/// Finds the byte index of the closing `>` of an HTML tag starting at `html[0] == '<'`,
/// respecting single- and double-quoted attribute values.
fn find_tag_end(html: &str) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut i = 1;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
        i += 1;
    }
    None
}

fn inject_source_attributes(html: &str, queues: &mut AnnotationQueues) -> String {
    let mut out = String::with_capacity(html.len() + 48 * queues.entries.len());
    let mut rest = html;
    let mut skip_pre: usize = 0;
    let mut skip_svg: usize = 0;
    let mut skip_script: usize = 0;
    let mut skip_style: usize = 0;
    let mut skip_footnotes: usize = 0;

    while let Some(lt) = rest.find('<') {
        out.push_str(rest.at(..lt));
        rest = rest.at(lt..);

        // Copy HTML comments verbatim.
        if rest.starts_with("<!--") {
            let end = rest.find("-->").map_or(rest.len(), |pos| pos + 3);
            out.push_str(rest.at(..end));
            rest = rest.at(end..);
            continue;
        }
        let Some(gt) = find_tag_end(rest) else {
            out.push_str(rest);
            return out;
        };
        let tag_slice = rest.at(..=gt);
        let inner = rest.at(1..gt);
        rest = rest.at(gt + 1..);

        let trimmed = inner.trim_start();
        if let Some(closing) = trimmed.strip_prefix('/') {
            let name_end = closing
                .find(|c: char| c.is_ascii_whitespace() || c == '/')
                .unwrap_or(closing.len());
            let name = closing.at(..name_end).to_ascii_lowercase();
            weavon_ast::match_name! { name.as_str(),
                "pre" => skip_pre = skip_pre.saturating_sub(1),
                "svg" => skip_svg = skip_svg.saturating_sub(1),
                "script" => skip_script = skip_script.saturating_sub(1),
                "style" => skip_style = skip_style.saturating_sub(1),
                "section" => skip_footnotes = skip_footnotes.saturating_sub(1),
                _ => {}
            }
            out.push_str(tag_slice);
            continue;
        }

        if trimmed.starts_with('!') || trimmed.starts_with('?') {
            out.push_str(tag_slice);
            continue;
        }

        let name_end = trimmed
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(trimmed.len());
        let raw_name = trimmed.at(..name_end);
        let name = raw_name.to_ascii_lowercase();
        let attrs_part = trimmed.at(name_end..);
        let self_closing = inner.trim_end().ends_with('/');

        if skip_script > 0 {
            if name == "script" && !self_closing {
                skip_script += 1;
            }
            out.push_str(tag_slice);
            continue;
        }
        if skip_style > 0 {
            if name == "style" && !self_closing {
                skip_style += 1;
            }
            out.push_str(tag_slice);
            continue;
        }
        if skip_svg > 0 {
            if name == "svg" && !self_closing {
                skip_svg += 1;
            }
            out.push_str(tag_slice);
            continue;
        }
        if skip_pre > 0 {
            if name == "pre" && !self_closing {
                skip_pre += 1;
            }
            out.push_str(tag_slice);
            continue;
        }
        if skip_footnotes > 0 {
            if name == "section" && !self_closing {
                skip_footnotes += 1;
            }
            out.push_str(tag_slice);
            continue;
        }

        if name == "section"
            && !self_closing
            && (attrs_part.contains(r#"id="footnotes""#)
                || attrs_part.contains(r#"class="footnotes"#))
        {
            skip_footnotes += 1;
            out.push_str(tag_slice);
            continue;
        }

        if name == "script" && !self_closing {
            skip_script += 1;
            out.push_str(tag_slice);
            continue;
        }
        if name == "style" && !self_closing {
            skip_style += 1;
            out.push_str(tag_slice);
            continue;
        }
        if name == "svg" && !self_closing {
            skip_svg += 1;
            out.push_str(tag_slice);
            continue;
        }

        let is_synthetic_div = name == "div"
            && (attrs_part.contains(r#"class="sourceCode""#)
                || attrs_part.contains(r#"class="sourceCode "#)
                || attrs_part.contains(r#"class="callout-title""#));

        let (annotation, is_heading) = match name.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => (queues.headings.pop_front(), true),
            "p" => (queues.paras.pop_front(), false),
            "li" => (queues.items.pop_front(), false),
            "blockquote" => (queues.blockquotes.pop_front(), false),
            "pre" => {
                if !self_closing {
                    skip_pre += 1;
                }
                (queues.codeblocks.pop_front(), false)
            }
            "table" => (queues.tables.pop_front(), false),
            "figure" => (queues.figures.pop_front(), false),
            "div" if !is_synthetic_div => (queues.divs.pop_front(), false),
            _ => (None, false),
        };

        if let Some(ann) = annotation {
            let prefix_len = 1 + (trimmed.as_ptr() as usize - inner.as_ptr() as usize) + name_end;
            out.push_str(tag_slice.at(..prefix_len));
            out.push_str(&weavon_ast::join_text!(
                " data-source-line=\"",
                ann.start_line,
                "\" data-source-line-end=\"",
                ann.end_line,
                "\""
            ));
            if is_heading {
                out.push_str(&weavon_ast::join_text!(
                    " data-wv-line=\"",
                    ann.start_line,
                    "\""
                ));
            }
            out.push_str(tag_slice.at(prefix_len..));
        } else {
            out.push_str(tag_slice);
        }
    }
    out.push_str(rest);
    out
}

/// Fallback heading-only annotator used when a reader does not record source spans.
pub(super) fn annotate_headings_fallback(
    html: &str,
    source: &str,
) -> (String, Vec<SourceMapEntry>) {
    let index = LineIndex::new(source);
    let heads = crate::lsp::references::headings(source);
    let mut out = String::with_capacity(html.len() + 48 * heads.len());
    let mut entries = Vec::with_capacity(heads.len());
    let mut rest = html;
    let mut lines = heads.iter().map(|heading| {
        u32::try_from(heading.start)
            .ok()
            .and_then(|start| index.line_col(source, start))
            .map_or(1, |at| at.line)
    });
    let mut idx = 0usize;
    while let Some(at) = rest.find("<h") {
        let tag = rest.as_bytes().get(at + 2..at + 4);
        out.push_str(rest.at(..at + 2));
        rest = rest.at(at + 2..);
        if let Some(&[level @ b'1'..=b'6', b' ' | b'>']) = tag
            && let Some(line) = lines.next()
        {
            out.push(char::from(level));
            out.push_str(&format!(
                " data-source-line=\"{}\" data-source-line-end=\"{}\" data-wv-line=\"{}\"",
                line, line, line
            ));
            rest = rest.at(1..);
            entries.push(SourceMapEntry {
                id: weavon_ast::join_text!("wv-block-", idx),
                kind: "heading",
                tag: heading_tag(i64::from(level - b'0')),
                start_line: line,
                end_line: line,
            });
            idx += 1;
        }
    }
    out.push_str(rest);
    (out, entries)
}
