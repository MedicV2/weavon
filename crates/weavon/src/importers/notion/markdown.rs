//! Reads the Markdown of a Notion export.

use weavon_ast::callout::{CalloutCollapse, CalloutKind};
use weavon_ast::{
    Alignment, Attr, Block, Caption, Cell, ColSpec, ColWidth, Inline, Meta, MetaValue, Pandoc, Row,
    Table, TableBody, TableFoot, TableHead,
};
use weavon_core::{Context, Extension, ReaderOptions, Result, default_extensions};

use crate::importers::{make_callout_block, meta_inlines};

use super::MAX_BLOCK_NESTING;

fn notion_markdown_options(options: &ReaderOptions) -> ReaderOptions {
    let mut opts = options.clone();
    opts.extensions = default_extensions("markdown");
    for ext in [
        Extension::TaskLists,
        Extension::PipeTables,
        Extension::Strikeout,
        Extension::FencedCodeBlocks,
        Extension::BacktickCodeBlocks,
        Extension::FencedCodeAttributes,
        Extension::AutoIdentifiers,
        Extension::FencedDivs,
        Extension::TexMathDollars,
        Extension::Footnotes,
    ] {
        opts.extensions.enable(ext);
    }
    opts.native_features = true;
    opts
}

pub(super) fn parse_notion_markdown(
    text: &str,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let md_opts = notion_markdown_options(options);
    let mut meta = Meta::default();

    // Extract optional Notion header property lines immediately after a leading `# Title`.
    let (title_line, properties, body_text) = split_notion_md_properties(text);
    if let Some(title) = &title_line {
        meta.insert("title", meta_inlines(title));
    }

    let mut blocks = Vec::new();
    if let Some(title) = title_line {
        let heading_doc = weavon_markdown::read_markdown(
            &weavon_ast::join_text!("# ", title, "\n"),
            "notion.md",
            &md_opts,
            context,
        )?;
        blocks.extend(heading_doc.blocks);
    }
    if !properties.is_empty() {
        apply_properties_to_meta(&properties, &mut meta);
        blocks.push(build_properties_table(&properties));
    }

    let parsed_body = parse_notion_md_chunks(&body_text, 0, &md_opts, context)?;
    blocks.extend(parsed_body);

    Ok(Pandoc { meta, blocks })
}

/// Splits a leading `# Title` and contiguous `Key: Value` Notion property lines
/// from the Markdown body.
fn split_notion_md_properties(text: &str) -> (Option<String>, Vec<(String, String)>, String) {
    let lines: Vec<&str> = text.lines().collect();
    let mut idx = 0usize;
    while lines.get(idx).is_some_and(|l| l.trim().is_empty()) {
        idx += 1;
    }
    let Some(first) = lines.get(idx) else {
        return (None, Vec::new(), String::new());
    };
    let Some(title_raw) = first.strip_prefix("# ") else {
        return (None, Vec::new(), text.to_owned());
    };
    let title = title_raw.trim().to_owned();
    let after_title = idx + 1;
    let mut scan = after_title;
    // Allow at most one blank line between `# Title` and property block.
    if lines.get(scan).is_some_and(|l| l.trim().is_empty()) {
        scan += 1;
    }
    let mut props: Vec<(String, String)> = Vec::new();
    let mut prop_end = scan;
    while let Some(&line) = lines.get(prop_end) {
        if line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = parse_property_line(line) {
            props.push((k, v));
            prop_end += 1;
        } else {
            props.clear();
            break;
        }
    }
    let is_property_block = props.len() >= 2
        || (props.len() == 1
            && props
                .first()
                .is_some_and(|(k, _)| is_known_notion_property(k)));
    if is_property_block {
        let rest = lines.get(prop_end..).unwrap_or_default().join("\n");
        (Some(title), props, rest)
    } else {
        let rest = lines.get(after_title..).unwrap_or_default().join("\n");
        (Some(title), Vec::new(), rest)
    }
}

fn parse_property_line(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    if trimmed.starts_with(['#', '-', '*', '>', '<', '`', '|']) {
        return None;
    }
    let (key, value) = trimmed.split_once(": ")?;
    let key = key.trim();
    let value = value.trim();
    if key.is_empty() || key.len() > 40 || value.is_empty() {
        return None;
    }
    if !key
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '/'))
    {
        return None;
    }
    Some((key.to_owned(), value.to_owned()))
}

fn is_known_notion_property(key: &str) -> bool {
    weavon_ast::is_name!(
        key.to_ascii_lowercase().as_str(),
        "created"
            | "created time"
            | "updated"
            | "last edited"
            | "last edited time"
            | "author"
            | "owner"
            | "assignee"
            | "status"
            | "tags"
            | "tag"
            | "category"
            | "date"
            | "priority"
            | "url"
    )
}

pub(super) fn apply_properties_to_meta(properties: &[(String, String)], meta: &mut Meta) {
    for (k, v) in properties {
        weavon_ast::match_name! { k.to_ascii_lowercase().as_str(),
            "author" | "owner" | "created by" => {
                if meta.get("author").is_none() {
                    meta.insert("author", MetaValue::MetaList(vec![meta_inlines(v)]));
                }
            },
            "date" | "created" | "created time" | "last edited" | "updated" => {
                if meta.get("date").is_none() {
                    meta.insert("date", meta_inlines(v));
                }
            },
            "tags" | "tag" => {
                let items: Vec<MetaValue> = v
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(meta_inlines)
                    .collect();
                if !items.is_empty() && meta.get("tags").is_none() {
                    meta.insert("tags", MetaValue::MetaList(items));
                }
            },
            _ => {}
        }
    }
}

fn build_properties_table(properties: &[(String, String)]) -> Block {
    let text_cell = |s: &str| Cell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content: vec![Block::Plain(vec![Inline::Str(
            weavon_core::shared::text_from(s),
        )])],
    };
    let head = TableHead {
        attr: Attr::default(),
        rows: vec![Row {
            attr: Attr::default(),
            cells: vec![text_cell("Property"), text_cell("Value")],
        }],
    };
    let body_rows: Vec<Row> = properties
        .iter()
        .map(|(k, v)| Row {
            attr: Attr::default(),
            cells: vec![text_cell(k), text_cell(v)],
        })
        .collect();
    Block::Table(Box::new(Table {
        attr: Attr::new(
            "",
            vec![weavon_core::shared::text_from("notion-properties")],
            Vec::new(),
        ),
        caption: Caption::default(),
        col_specs: vec![
            ColSpec {
                align: Alignment::AlignDefault,
                width: ColWidth::ColWidthDefault,
            },
            ColSpec {
                align: Alignment::AlignDefault,
                width: ColWidth::ColWidthDefault,
            },
        ],
        head,
        bodies: vec![TableBody {
            attr: Attr::default(),
            row_head_columns: 0,
            head: Vec::new(),
            body: body_rows,
        }],
        foot: TableFoot::default(),
    }))
}

fn parse_notion_md_chunks(
    text: &str,
    depth: usize,
    md_opts: &ReaderOptions,
    context: &mut Context,
) -> Result<Vec<Block>> {
    if depth >= MAX_BLOCK_NESTING {
        let doc = weavon_markdown::read_markdown(text, "notion.md", md_opts, context)?;
        return Ok(doc.blocks);
    }

    let lines: Vec<&str> = text.lines().collect();
    let mut blocks = Vec::new();
    let mut plain_buf = String::new();
    let mut in_fence: Option<(char, usize)> = None;
    let mut i = 0usize;

    let flush_plain = |buf: &mut String, out: &mut Vec<Block>, ctx: &mut Context| -> Result<()> {
        if buf.trim().is_empty() {
            buf.clear();
            return Ok(());
        }
        let doc = weavon_markdown::read_markdown(buf, "notion.md", md_opts, ctx)?;
        out.extend(doc.blocks);
        buf.clear();
        Ok(())
    };

    while let Some(&line) = lines.get(i) {
        let trimmed = line.trim();

        // Track fenced code blocks so `<aside>` / `<details>` inside code stay literal.
        if let Some((fence_ch, fence_len)) = in_fence {
            if is_closing_fence(trimmed, fence_ch, fence_len) {
                in_fence = None;
            }
            plain_buf.push_str(line);
            plain_buf.push('\n');
            i += 1;
            continue;
        }
        if let Some(fence) = opening_fence(trimmed) {
            in_fence = Some(fence);
            plain_buf.push_str(line);
            plain_buf.push('\n');
            i += 1;
            continue;
        }

        // Notion `<aside>...</aside>` callout block.
        if starts_with_tag_ci(trimmed, "<aside") {
            flush_plain(&mut plain_buf, &mut blocks, context)?;
            let (inner, next_i) = collect_tag_block(&lines, i, "aside");
            let (kind, cleaned_inner) = extract_callout_icon_and_body(&inner);
            let body = parse_notion_md_chunks(&cleaned_inner, depth + 1, md_opts, context)?;
            blocks.push(make_callout_block(
                kind,
                None,
                CalloutCollapse::None,
                Vec::new(),
                body,
            ));
            i = next_i;
            continue;
        }

        // Notion `<details><summary>...</summary>...</details>` toggle block.
        if starts_with_tag_ci(trimmed, "<details") {
            flush_plain(&mut plain_buf, &mut blocks, context)?;
            let (inner, next_i) = collect_tag_block(&lines, i, "details");
            let (summary, body_md) = extract_details_summary(&inner);
            let body = parse_notion_md_chunks(&body_md, depth + 1, md_opts, context)?;
            blocks.push(make_callout_block(
                CalloutKind::Note,
                summary.map(weavon_core::shared::text_owned),
                CalloutCollapse::Closed,
                vec![weavon_core::shared::text_from("toggle")],
                body,
            ));
            i = next_i;
            continue;
        }

        plain_buf.push_str(line);
        plain_buf.push('\n');
        i += 1;
    }

    flush_plain(&mut plain_buf, &mut blocks, context)?;
    Ok(blocks)
}

fn opening_fence(trimmed: &str) -> Option<(char, usize)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    (count >= 3).then_some((first, count))
}

fn is_closing_fence(trimmed: &str, ch: char, min_len: usize) -> bool {
    let count = trimmed.chars().take_while(|&c| c == ch).count();
    count >= min_len
        && trimmed
            .get(count * ch.len_utf8()..)
            .is_some_and(|s| s.trim().is_empty())
}

fn starts_with_tag_ci(trimmed: &str, prefix: &str) -> bool {
    trimmed
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        && trimmed
            .as_bytes()
            .get(prefix.len())
            .is_none_or(|&b| b == b'>' || b.is_ascii_whitespace())
}

/// Collects lines from an opening `<tag...>` through its balanced closing `</tag>`.
fn collect_tag_block(lines: &[&str], start: usize, tag: &str) -> (String, usize) {
    let open_prefix = weavon_ast::join_text!("<", tag);
    let close_tag = weavon_ast::join_text!("</", tag, ">");
    let first = lines.get(start).map_or("", |l| l.trim());
    let after_open = first.split_once('>').map_or("", |(_, rest)| rest);

    // Single-line `<aside>...</aside>`.
    if let Some(close_pos) = find_ascii_ci(after_open, &close_tag) {
        return (
            after_open.get(..close_pos).unwrap_or("").trim().to_owned(),
            start + 1,
        );
    }

    let mut inner = String::new();
    if !after_open.trim().is_empty() {
        inner.push_str(after_open);
        inner.push('\n');
    }

    let mut depth = 1usize;
    let mut i = start + 1;
    while let Some(&line) = lines.get(i) {
        let trimmed = line.trim();
        if starts_with_tag_ci(trimmed, &open_prefix) {
            depth += 1;
            inner.push_str(line);
            inner.push('\n');
        } else if let Some(close_pos) = find_ascii_ci(line, &close_tag) {
            depth -= 1;
            if depth == 0 {
                let before = line.get(..close_pos).unwrap_or("");
                if !before.trim().is_empty() {
                    inner.push_str(before);
                    inner.push('\n');
                }
                return (inner, i + 1);
            }
            inner.push_str(line);
            inner.push('\n');
        } else {
            inner.push_str(line);
            inner.push('\n');
        }
        i += 1;
    }
    (inner, i)
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    h.windows(n.len()).position(|w| w.eq_ignore_ascii_case(n))
}

fn extract_details_summary(inner: &str) -> (Option<String>, String) {
    if let Some(open) = find_ascii_ci(inner, "<summary")
        && let Some(gt_rel) = inner.get(open..).and_then(|s| s.find('>'))
    {
        let content_start = open + gt_rel + 1;
        if let Some(after_open) = inner.get(content_start..)
            && let Some(close_rel) = find_ascii_ci(after_open, "</summary>")
        {
            let summary = after_open.get(..close_rel).unwrap_or("").trim().to_owned();
            let after_close = close_rel + "</summary>".len();
            let mut rest = String::new();
            rest.push_str(inner.get(..open).unwrap_or("").trim());
            if !rest.is_empty() {
                rest.push('\n');
            }
            rest.push_str(after_open.get(after_close..).unwrap_or("").trim_start());
            return ((!summary.is_empty()).then_some(summary), rest);
        }
    }
    (None, inner.to_owned())
}

fn extract_callout_icon_and_body(inner: &str) -> (CalloutKind, String) {
    let mut rest = inner.trim_start();
    // Strip leading Notion icon `<img ...>` tag if present.
    if starts_with_tag_ci(rest, "<img")
        && let Some((_, tail)) = rest.split_once('>')
    {
        rest = tail.trim_start();
    }
    if let Some((kind, after)) = match_callout_emoji(rest) {
        return (kind, after.trim_start().to_owned());
    }
    (CalloutKind::Note, rest.to_owned())
}

pub(super) fn match_callout_emoji(text: &str) -> Option<(CalloutKind, &str)> {
    const TABLE: &str =
        "💡:t ⚠️:w ⚠:w 🚨:w ℹ️:i ℹ:i ❗:m ‼️:m 🔥:d ❌:d 🛑:d ✅:s ☑️:s ❓:q 📝:n 📌:n 💬:n";
    for entry in TABLE.split(' ') {
        if let Some((emoji, code)) = entry.split_once(':')
            && let Some(after) = text.strip_prefix(emoji)
        {
            let kind = weavon_ast::match_name! { code,
                "t" => CalloutKind::Tip,
                "w" => CalloutKind::Warning,
                "i" => CalloutKind::Info,
                "m" => CalloutKind::Important,
                "d" => CalloutKind::Danger,
                "s" => CalloutKind::Success,
                "q" => CalloutKind::Question,
                _ => CalloutKind::Note,
            };
            return Some((kind, after));
        }
    }
    None
}
