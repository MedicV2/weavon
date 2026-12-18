//! The parser of Mermaid flowcharts (`flowchart` and `graph`).
//!
//! It reads nodes with shapes and quoted labels, edges with labels and
//! chains, the `&` node lists and `subgraph ... end` groups. Statements
//! for styles and clicks (`classDef`, `class`, `style`, `linkStyle`,
//! `click`) have no effect on the layout, so the parser skips them.

use super::budget::Budget;
use super::error::ParseError;
use super::graph::{Direction, Edge, Endpoint, Graph, Limits, Shape};
use super::svg::{Marker, Stroke};
use weavon_ast::slicing::SliceExt as _;

/// Statements that the parser skips.
const SKIPPED: &str = "click accTitle accDescr direction";

/// Parses a flowchart. `body` are the statements after the header line.
pub(crate) fn parse_flowchart(
    header_line: usize,
    header: &str,
    body: &[(usize, &str)],
    limits: Limits,
    budget: &Budget,
) -> Result<Graph, ParseError> {
    let mut graph = Graph::new(limits);
    let header_parts = split_statements(header, budget)?;
    let head = header_parts.first().copied().unwrap_or("");
    let mut words = head.split_whitespace();
    words.next();
    if let Some(word) = words.next() {
        graph.direction = Direction::parse(word)
            .ok_or_else(|| weavon_ast::join_text!("unknown flowchart direction '", word, "'"))?;
    }
    // The groups are made before the statements run, so an edge can name a
    // group that is declared later. Mermaid resolves it the same way, and a
    // group id wins over a node id.
    precreate_groups(&mut graph, header_line, &header_parts, budget, body)?;
    let mut next_group = 0usize;
    let mut open_groups: Vec<usize> = Vec::new();
    let mut parse_statement = |line_number: usize, statement: &str| -> Result<(), ParseError> {
        budget.step()?;
        let statement = statement.trim();
        if statement.is_empty() {
            return Ok(());
        }
        let first = statement.split_whitespace().next().unwrap_or_default();
        if first == "end" && statement == "end" {
            if open_groups.pop().is_none() {
                return Err(ParseError::syntax(line_number, "'end' without 'subgraph'"));
            }
            return Ok(());
        }
        if first == "subgraph" {
            let group = next_group;
            next_group += 1;
            open_groups.push(group);
            return Ok(());
        }
        if first == "classDef" || first == "class" || first == "style" || first == "linkStyle" {
            let rest = statement.get(first.len()..).unwrap_or("");
            weavon_ast::match_name! { first,
                "classDef" => graph.styles.class_def(rest),
                "class" => graph.styles.assign_class(rest),
                "style" => graph.styles.direct(rest),
                _ => graph.styles.link(rest),
            }
            return Ok(());
        }
        if SKIPPED.split(' ').any(|s| s == first) {
            return Ok(());
        }
        parse_chain(&mut graph, statement, &open_groups, budget)
            .map_err(|message| ParseError::syntax(line_number, message))
    };
    for &statement in header_parts.get(1..).unwrap_or(&[]) {
        parse_statement(header_line, statement)?;
    }
    for &(line_number, line) in body {
        for statement in split_statements(line, budget)? {
            parse_statement(line_number, statement)?;
        }
    }
    if !open_groups.is_empty() {
        return Err(ParseError::plain("a 'subgraph' has no 'end'"));
    }
    Ok(graph)
}

fn precreate_groups(
    graph: &mut Graph,
    header_line: usize,
    header_parts: &[&str],
    budget: &Budget,
    body: &[(usize, &str)],
) -> Result<(), ParseError> {
    let mut depth = 0usize;
    let mut scan = |line_number: usize, statement: &str| -> Result<(), ParseError> {
        budget.step()?;
        let statement = statement.trim();
        if statement == "end" {
            depth = depth.saturating_sub(1);
        } else if statement.split_whitespace().next() == Some("subgraph") {
            let rest = statement.strip_prefix("subgraph").unwrap_or("").trim();
            let (id, title) = subgraph_title(rest);
            graph
                .group(
                    Some(id.as_str()).filter(|id| !id.is_empty()),
                    title.unwrap_or_else(|| id.clone()),
                    depth,
                )
                .map_err(|message| ParseError::syntax(line_number, message))?;
            depth += 1;
        }
        Ok(())
    };
    for &statement in header_parts.get(1..).unwrap_or(&[]) {
        scan(header_line, statement)?;
    }
    for &(line_number, line) in body {
        for statement in split_statements(line, budget)? {
            scan(line_number, statement)?;
        }
    }
    Ok(())
}

/// Splits a line at `;` outside quotes, brackets and `|...|` edge labels.
fn split_statements<'a>(line: &'a str, budget: &Budget) -> crate::StrResult<Vec<&'a str>> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut quoted = false;
    let mut piped = false;
    let mut start = 0;
    for (index, c) in line.char_indices() {
        budget.step()?;
        match c {
            '"' if !piped => quoted = !quoted,
            '|' if !quoted && depth <= 0 => piped = !piped,
            '[' | '(' | '{' if !quoted && !piped => depth += 1,
            ']' | ')' | '}' if !quoted && !piped => depth -= 1,
            ';' if !quoted && !piped && depth <= 0 => {
                if let Some(part) = line.get(start..index) {
                    parts.push(part);
                }
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(line.get(start..).unwrap_or(""));
    Ok(parts)
}

/// Reads `id [Title]`, `id["Title"]`, `"Title"` or `id`.
fn subgraph_title(rest: &str) -> (String, Option<String>) {
    if let Some(stripped) = rest.strip_prefix('"') {
        let title = stripped.strip_suffix('"').unwrap_or(stripped).to_owned();
        return (title.clone(), Some(title));
    }
    match rest.split_once('[') {
        Some((id_raw, after)) => {
            let inner = after.trim_end();
            let id = id_raw.trim().to_owned();
            let inner = inner.strip_suffix(']').unwrap_or(inner).trim();
            let inner = inner
                .strip_prefix('"')
                .and_then(|text| text.strip_suffix('"'))
                .unwrap_or(inner);
            (id, Some(inner.to_owned()))
        }
        None => (rest.to_owned(), None),
    }
}

/// A cursor over a statement.
struct Cursor<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Cursor<'a> {
    fn rest(&self) -> &'a str {
        self.text.get(self.at..).unwrap_or("")
    }

    fn skip_space(&mut self) {
        let rest = self.rest();
        self.at += rest.len() - rest.trim_start().len();
    }

    fn eat(&mut self, prefix: &str) -> bool {
        if self.rest().starts_with(prefix) {
            self.at += prefix.len();
            true
        } else {
            false
        }
    }

    fn done(&self) -> bool {
        self.at >= self.text.len()
    }
}

/// The shapes and their delimiters, the longest opening first:
/// `(open_bytes, close_bytes, len, shape)`.
const SHAPES: &[([u8; 2], [u8; 2], u8, Shape)] = &[
    (*b"([", *b"])", 2, Shape::Stadium),
    (*b"[(", *b")]", 2, Shape::Database),
    (*b"((", *b"))", 2, Shape::Circle),
    (*b"[[", *b"]]", 2, Shape::Subroutine),
    (*b"{{", *b"}}", 2, Shape::Hexagon),
    (*b"[/", *b"/]", 2, Shape::Parallelogram),
    (*b"[\\", *b"\\]", 2, Shape::Parallelogram),
    (*b"[ ", *b"] ", 1, Shape::Box),
    (*b"( ", *b") ", 1, Shape::Rounded),
    (*b"{ ", *b"} ", 1, Shape::Diamond),
    (*b"> ", *b"] ", 1, Shape::Asymmetric),
];

fn parse_endpoint(
    graph: &mut Graph,
    cursor: &mut Cursor,
    groups: &[usize],
) -> crate::StrResult<Endpoint> {
    cursor.skip_space();
    let rest = cursor.rest();
    let mut end = 0;
    let bytes = rest.as_bytes();
    while end < bytes.len() {
        let c = bytes[end];
        let ok = c.is_ascii_alphanumeric()
            || c == b'_'
            || c >= 0x80
            || ((c == b'-' || c == b'.')
                && end > 0
                && bytes
                    .get(end + 1)
                    .is_some_and(|n| n.is_ascii_alphanumeric()));
        if !ok {
            break;
        }
        end += 1;
    }
    // A UTF-8 character boundary: back up to it.
    while end > 0 && !rest.is_char_boundary(end) {
        end -= 1;
    }
    if end == 0 {
        let shown = super::prefix(rest, 12);
        return Err(weavon_ast::join_text!("expected a node at '", shown, "'").into());
    }
    let id = rest.get(..end).unwrap_or("");
    cursor.at += end;
    let endpoint = match graph.group_named(id) {
        Some(group) => Endpoint::Group(group),
        None => {
            let index = graph.node(id)?;
            graph.place_in_groups(groups, index);
            Endpoint::Node(index)
        }
    };
    for &(ref open_b, ref close_b, len, shape) in SHAPES {
        let n = usize::from(len);
        let open = std::str::from_utf8(open_b.at(..n)).unwrap_or("");
        let close = std::str::from_utf8(close_b.at(..n)).unwrap_or("");
        if cursor.eat(open) {
            let label = read_label(cursor, close)?;
            // A shape after a group id changes nothing, as in Mermaid.
            if let Endpoint::Node(index) = endpoint
                && let Some(node) = graph.nodes.get_mut(index)
            {
                node.label = label;
                node.shape = shape;
            }
            break;
        }
    }
    // `:::class` names a style class.
    if cursor.eat(":::") {
        let rest = cursor.rest();
        let len = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(rest.len());
        let class = rest.get(..len).unwrap_or("");
        cursor.at += len;
        if !class.is_empty() {
            graph.styles.inline_class(id, class);
        }
    }
    Ok(endpoint)
}

/// Reads a label up to `close`. A label in double quotes can hold the
/// delimiters.
fn read_label(cursor: &mut Cursor, close: &str) -> crate::StrResult<String> {
    let rest = cursor.rest();
    let trimmed = rest.trim_start();
    if let Some(quoted) = trimmed.strip_prefix('"')
        && let Some((label, after)) = quoted.split_once('"')
    {
        let after_trim = after.trim_start();
        if let Some(remaining) = after_trim.strip_prefix(close) {
            cursor.at = cursor.text.len() - remaining.len();
            return Ok(unescape_entities(label));
        }
    }
    match rest.split_once(close) {
        Some((before, _)) => {
            let label = before.trim().to_owned();
            cursor.at += before.len() + close.len();
            Ok(unescape_entities(&label))
        }
        None => Err(weavon_ast::join_text!("a node label has no closing '", close, "'").into()),
    }
}

/// Decodes `#quot;`, `#amp;`, `#lt;`, `#gt;` and `#35;`-style codes of Mermaid.
fn unescape_entities(text: &str) -> String {
    if !text.contains('#') {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('#') {
        out.push_str(before);
        // A code is at most 10 bytes, so the scan for `;` stops there and
        // a long run of `#` takes linear time.
        let window = after
            .as_bytes()
            .get(..after.len().min(12))
            .unwrap_or_default();
        let decoded = window.iter().position(|&b| b == b';').and_then(|end| {
            let name = after.get(..end)?;
            let c = weavon_ast::match_name! { name,
                "quot" => Some('"'),
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                _ => name.parse::<u32>().ok().and_then(char::from_u32),
            }?;
            Some((c, end))
        });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = after.get(end + 1..).unwrap_or("");
            }
            None => {
                out.push('#');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// One link between two node lists.
struct Link {
    stroke: Stroke,
    head: Option<Marker>,
    tail: Option<Marker>,
    label: Option<String>,
}

/// Reads a link such as `-->`, `-.->`, `==>`, `---`, `<-->`, `-- text -->`
/// or `-->|text|`. Returns `None` when no link starts at the cursor.
fn parse_link(cursor: &mut Cursor) -> crate::StrResult<Option<Link>> {
    cursor.skip_space();
    let start = cursor.at;
    let tail = cursor.eat("<").then_some(Marker::Arrow);
    let rest = cursor.rest();
    let run = rest
        .find(|c: char| !matches!(c, '-' | '.' | '='))
        .unwrap_or(rest.len());
    if run < 2 && !(run == 1 && rest.get(1..).is_some_and(|s| s.starts_with('>'))) {
        cursor.at = start;
        return Ok(None);
    }
    let first = rest.get(..run).unwrap_or("");
    cursor.at += run;
    let mut text_label = None;
    let mut body = first.to_owned();
    // `-- text -->`, `== text ==>` and `-. text .->`.
    let opens_text =
        weavon_ast::is_name!(first, "--" | "==" | "-.") && cursor.rest().starts_with(' ');
    let mut head = None;
    if opens_text && !cursor.rest().trim_start().starts_with(['>', '|']) {
        let closers: &[&str] = match first {
            "==" => &["==>", "==="],
            "-." => &[".->", ".-"],
            _ => &["-->", "---"],
        };
        let rest = cursor.rest();
        let found = closers
            .iter()
            .filter_map(|closer| rest.find(closer).map(|index| (index, *closer)))
            .min_by_key(|(index, _)| *index);
        if let Some((index, _)) = found {
            let text = rest.get(..index).unwrap_or("").trim();
            let text = text
                .strip_prefix('"')
                .and_then(|t| t.strip_suffix('"'))
                .unwrap_or(text);
            text_label = Some(unescape_entities(text));
            cursor.at += index;
            let rest = cursor.rest();
            let len = rest
                .find(|c: char| !matches!(c, '-' | '.' | '='))
                .unwrap_or(rest.len());
            body.push_str(rest.get(..len).unwrap_or(""));
            cursor.at += len;
        }
    }
    let rest = cursor.rest();
    let cross_or_circle = (rest.starts_with('x') || rest.starts_with('o'))
        && rest
            .get(1..)
            .is_some_and(|s| s.starts_with(|c: char| c.is_whitespace() || c == '|'));
    if rest.starts_with('>') {
        head = Some(Marker::Arrow);
        cursor.at += 1;
    } else if cross_or_circle {
        head = Some(if rest.starts_with('x') {
            Marker::Cross
        } else {
            Marker::Circle
        });
        cursor.at += 1;
    }
    let stroke = if body.contains('=') {
        Stroke::Thick
    } else if body.contains('.') {
        Stroke::Dashed
    } else {
        Stroke::Solid
    };
    cursor.skip_space();
    let mut label = text_label;
    if cursor.eat("|") {
        let rest = cursor.rest();
        let (before, _) = rest
            .split_once('|')
            .ok_or_else(|| "an edge label has no closing '|'".to_owned())?;
        let text = before.trim();
        let text = text
            .strip_prefix('"')
            .and_then(|t| t.strip_suffix('"'))
            .unwrap_or(text);
        label = Some(unescape_entities(text));
        cursor.at += before.len() + 1;
    }
    Ok(Some(Link {
        stroke,
        head,
        tail,
        label: label.filter(|text| !text.is_empty()),
    }))
}

/// Reads `A & B --> C --> D` and the like.
fn parse_chain(
    graph: &mut Graph,
    statement: &str,
    groups: &[usize],
    budget: &Budget,
) -> crate::StrResult<()> {
    let mut cursor = Cursor {
        text: statement,
        at: 0,
    };
    let mut previous = parse_list(graph, &mut cursor, groups, budget)?;
    loop {
        budget.step()?;
        cursor.skip_space();
        if cursor.done() {
            return Ok(());
        }
        let Some(link) = parse_link(&mut cursor)? else {
            let shown = super::prefix(cursor.rest(), 16);
            return Err(weavon_ast::join_text!("unexpected text '", shown, "'").into());
        };
        let next = parse_list(graph, &mut cursor, groups, budget)?;
        for &from in &previous {
            for &to in &next {
                budget.step()?;
                graph.edge(Edge {
                    from,
                    to,
                    label: link.label.clone(),
                    stroke: link.stroke,
                    head: link.head,
                    tail: link.tail,
                })?;
            }
        }
        previous = next;
    }
}

fn parse_list(
    graph: &mut Graph,
    cursor: &mut Cursor,
    groups: &[usize],
    budget: &Budget,
) -> crate::StrResult<Vec<Endpoint>> {
    let mut nodes = vec![parse_endpoint(graph, cursor, groups)?];
    loop {
        budget.step()?;
        cursor.skip_space();
        if !cursor.eat("&") {
            return Ok(nodes);
        }
        nodes.push(parse_endpoint(graph, cursor, groups)?);
    }
}
