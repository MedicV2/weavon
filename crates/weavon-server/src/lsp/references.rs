use weavon_ast::slicing::SliceExt as _;

/// A heading of a Markdown source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Heading {
    pub(crate) level: usize,
    pub(crate) title: String,
    /// The byte range of the heading line (both lines of a setext heading).
    pub(crate) start: usize,
    pub(crate) end: usize,
}

/// Returns the ATX and setext headings of Markdown text, outside YAML
/// front matter and fenced code.
pub(crate) fn headings(text: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut fence: Option<&str> = None;
    let mut offset = 0;
    let mut previous: Option<(usize, &str)> = None;
    let mut front = text.starts_with("---\n") || text.starts_with("---\r\n");
    for (index, raw) in text.split_inclusive('\n').enumerate() {
        let start = offset;
        offset += raw.len();
        let line = raw.trim_end_matches(['\n', '\r']);
        let trimmed = line.trim_start();
        if front {
            front = index == 0 || !matches!(line, "---" | "...");
            continue;
        }
        if let Some(marker) = fence {
            if trimmed.starts_with(marker) {
                fence = None;
            }
            continue;
        }
        if let Some(marker) = ["```", "~~~"].into_iter().find(|m| trimmed.starts_with(m)) {
            fence = Some(marker);
            previous = None;
            continue;
        }
        let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
        let indent = line.len() - trimmed.len();
        if indent < 4
            && (1..=6).contains(&hashes)
            && trimmed
                .at(hashes..)
                .chars()
                .next()
                .is_none_or(char::is_whitespace)
        {
            let mut title = trimmed.at(hashes..).trim();
            if let Some(cut) = title.rfind(" {").filter(|_| title.ends_with('}')) {
                title = title.at(..cut);
            }
            out.push(Heading {
                level: hashes,
                title: title.trim_end_matches('#').trim().to_owned(),
                start,
                end: start + line.len(),
            });
            previous = None;
            continue;
        }
        let underline = !trimmed.is_empty()
            && indent < 4
            && (trimmed.bytes().all(|b| b == b'=') || trimmed.bytes().all(|b| b == b'-'));
        match previous {
            Some((first, title)) if underline => {
                out.push(Heading {
                    level: if trimmed.starts_with('=') { 1 } else { 2 },
                    title: title.trim().to_owned(),
                    start: first,
                    end: start + line.len(),
                });
                previous = None;
            }
            _ => previous = (!trimmed.is_empty()).then_some((start, line)),
        }
    }
    out
}

/// Returns each `{#label ...}` identifier with the byte offset of its first
/// character.
pub(super) fn labels(text: &str) -> Vec<(&str, usize)> {
    text.match_indices("{#")
        .filter_map(|(at, _)| {
            let rest = text.at(at + 2..);
            let len = rest
                .find(|c: char| c.is_whitespace() || c == '}')
                .unwrap_or(rest.len());
            (len > 0).then(|| (rest.at(..len), at + 2))
        })
        .collect()
}

/// One BibTeX entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BibEntry {
    pub(crate) key: String,
    /// The line of the entry, from 0.
    pub(crate) line: usize,
    pub(crate) title: String,
    pub(crate) author: String,
    pub(crate) year: String,
}

/// Returns the entries of BibTeX or BibLaTeX text, without `@string`,
/// `@preamble` and `@comment`.
pub(crate) fn bib_entries(text: &str) -> Vec<BibEntry> {
    let mut out = Vec::new();
    let mut line_no = 0usize;
    let mut last_at = 0usize;
    for (at, _) in text.match_indices('@') {
        line_no += text.at(last_at..at).bytes().filter(|&b| b == b'\n').count();
        last_at = at;
        let rest = text.at(at + 1..);
        let Some(open) = rest.find(['{', '(']) else {
            continue;
        };
        let kind = rest.at(..open).trim();
        if kind.is_empty()
            || !kind.bytes().all(|b| b.is_ascii_alphabetic())
            || ["string", "preamble", "comment"]
                .iter()
                .any(|k| kind.eq_ignore_ascii_case(k))
        {
            continue;
        }
        let body = rest.at(open + 1..);
        let end = body.find("\n@").unwrap_or(body.len());
        let entry = body.at(..end);
        let Some(comma) = entry.find(',') else {
            continue;
        };
        let key = entry.at(..comma).trim();
        if key.is_empty() || key.contains(char::is_whitespace) {
            continue;
        }
        let fields = entry.at(comma..);
        out.push(BibEntry {
            key: key.to_owned(),
            line: line_no,
            title: bib_field(fields, "title"),
            author: bib_field(fields, "author"),
            year: bib_field(fields, "year"),
        });
    }
    out
}

fn bib_field(fields: &str, name: &str) -> String {
    let lower = fields.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower.at(from..).find(name) {
        let at = from + found;
        from = at + name.len();
        let before = lower.at(..at).chars().next_back();
        let after = lower.at(from..).trim_start();
        if !before.is_some_and(|c| c == ',' || c.is_whitespace()) || !after.starts_with('=') {
            continue;
        }
        let value = after.at(1..).trim_start();
        let offset = fields.len() - value.len();
        let value = fields.at(offset..);
        let text = match value.chars().next() {
            Some('{') => {
                let mut depth = 0;
                let end = value
                    .char_indices()
                    .find(|&(_, c)| {
                        depth += i32::from(c == '{') - i32::from(c == '}');
                        depth == 0
                    })
                    .map_or(value.len(), |(i, _)| i);
                value.at(1..end)
            }
            Some('"') => value.at(1..).split('"').next().unwrap_or_default(),
            _ => value.split([',', '\n', '}']).next().unwrap_or_default(),
        };
        return text
            .replace(['{', '}'], "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
    }
    String::new()
}

/// Extracts bibliography file names from YAML front matter, supporting scalars,
/// block lists (`- a.bib`), and inline flow sequences (`[a.bib, "b.bib"]`),
/// including multi-line flow sequences.
pub(super) fn front_matter_bibliography_names(text: &str) -> Vec<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return Vec::new();
    };
    if first.trim() != "---" {
        return Vec::new();
    }
    let mut names = Vec::new();
    let mut in_block_list = false;
    let mut flow_buf: Option<String> = None;
    for line in lines.take(200) {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            break;
        }
        if let Some(buf) = flow_buf.as_mut() {
            buf.push(' ');
            buf.push_str(trimmed);
            if buf.contains(']') {
                parse_inline_yaml_list(buf, &mut names);
                flow_buf = None;
            }
            continue;
        }
        if let Some(value) = line.strip_prefix("bibliography:") {
            let value = value.trim();
            if value.is_empty() {
                in_block_list = true;
            } else if value.starts_with('[') {
                in_block_list = false;
                if value.contains(']') {
                    parse_inline_yaml_list(value, &mut names);
                } else {
                    flow_buf = Some(value.to_owned());
                }
            } else {
                in_block_list = false;
                let cleaned = strip_yaml_scalar(value);
                if !cleaned.is_empty() {
                    names.push(cleaned);
                }
            }
        } else if in_block_list && let Some(item) = line.trim_start().strip_prefix("- ") {
            let cleaned = strip_yaml_scalar(item.trim());
            if !cleaned.is_empty() {
                names.push(cleaned);
            }
        } else if !trimmed.is_empty() && !trimmed.starts_with('#') {
            in_block_list = false;
        }
    }
    if let Some(buf) = flow_buf {
        parse_inline_yaml_list(&buf, &mut names);
    }
    names
}

fn parse_inline_yaml_list(raw: &str, out: &mut Vec<String>) {
    let inner = raw.trim().strip_prefix('[').unwrap_or(raw);
    let inner = inner.split_once(']').map_or(inner, |(head, _)| head);
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escape = false;
    for ch in inner.chars() {
        if escape {
            current.push(ch);
            escape = false;
            continue;
        }
        if let Some(q) = quote {
            if q == '"' && ch == '\\' {
                escape = true;
            } else if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
        } else {
            match ch {
                '"' | '\'' => quote = Some(ch),
                ',' => {
                    let item = current.trim();
                    if !item.is_empty() {
                        out.push(item.to_owned());
                    }
                    current.clear();
                }
                _ => current.push(ch),
            }
        }
    }
    let item = current.trim();
    if !item.is_empty() {
        out.push(item.to_owned());
    }
}

fn strip_yaml_scalar(value: &str) -> String {
    let trimmed = value.trim();
    if let Some(stripped) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return stripped.to_owned();
    }
    if let Some(stripped) = trimmed
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
    {
        return stripped.to_owned();
    }
    // Strip trailing YAML inline comment preceded by whitespace.
    let without_comment = trimmed
        .split_once(" #")
        .map_or(trimmed, |(head, _)| head.trim_end());
    without_comment.to_owned()
}
