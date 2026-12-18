use std::collections::HashMap;
use std::ops::Range;

use super::model::{Kind, Node, Scalar, Shape, label_words};
use super::value::{self, Value};
use crate::document::{BlockKind, TextBlock};
use crate::error::IndexError;
use crate::fold::fold;
use crate::limits::Interrupt;

const MAX_LABEL_BYTES: usize = 64;
const MAX_LABEL_WORDS: usize = 8;
const MAX_HITS: usize = 256;
const MAX_ROWS: usize = 10_000;
const LEADING_WORDS: [&str; 4] = ["the", "this", "our", "your"];
const LINKS: [&str; 6] = ["shall be", "will be", "equals", "is", "of", "="];
const MIN_TABLE_COLUMNS: usize = 2;
pub(super) const ROOT: usize = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Class {
    Scan,
    Suffix,
    Exact,
}

pub(super) struct Slot<'s> {
    pub(super) node: &'s Node,
    pub(super) parent: Option<usize>,
    pub(super) children: Vec<usize>,
}

pub(super) struct Fields<'s> {
    pub(super) slots: Vec<Slot<'s>>,
    labels: HashMap<Label, Vec<usize>>,
    tables: Vec<usize>,
}

#[derive(PartialEq, Eq, Hash)]
struct Label {
    scope: usize,
    key: String,
}

impl<'s> Fields<'s> {
    pub(super) fn new(root: &'s Node) -> Self {
        let mut fields = Fields {
            slots: Vec::new(),
            labels: HashMap::new(),
            tables: Vec::new(),
        };
        fields.add(root, None);
        fields
    }

    fn add(&mut self, node: &'s Node, parent: Option<usize>) {
        let id = self.slots.len();
        self.slots.push(Slot {
            node,
            parent,
            children: Vec::new(),
        });
        if let Some(parent) = parent {
            self.slots[parent].children.push(id);
            for label in &node.labels {
                self.name(parent, label.concat(), id);
            }
            let outer = &self.slots[parent];
            if let Some(grand) = outer.parent {
                let keys: Vec<String> = outer
                    .node
                    .labels
                    .iter()
                    .flat_map(|outer| {
                        node.labels
                            .iter()
                            .map(move |own| outer.concat() + &own.concat())
                    })
                    .collect();
                for key in keys {
                    self.name(grand, key, id);
                }
            }
        }
        match &node.shape {
            Shape::Object(children) => {
                for child in children {
                    self.add(child, Some(id));
                }
            }
            Shape::Array(item) if matches!(item.shape, Shape::Object(_)) => self.tables.push(id),
            _ => {}
        }
    }

    fn name(&mut self, scope: usize, key: String, slot: usize) {
        let slots = self.labels.entry(Label { scope, key }).or_default();
        if !slots.contains(&slot) {
            slots.push(slot);
        }
    }

    fn find(&self, scopes: &[usize], words: &[String]) -> Option<(usize, Class)> {
        for &scope in scopes.iter().rev() {
            for skip in 0..words.len() {
                let suffix = Label {
                    scope,
                    key: words[skip..].concat(),
                };
                let Some(slots) = self.labels.get(&suffix) else {
                    continue;
                };
                let &[slot] = slots.as_slice() else {
                    return None;
                };
                if skip == 0 {
                    return Some((slot, Class::Exact));
                }
                let head = Label {
                    scope,
                    key: words[..skip].concat(),
                };
                return (!self.labels.contains_key(&head)).then_some((slot, Class::Suffix));
            }
        }
        None
    }

    pub(super) fn path(&self, slot: usize) -> Vec<usize> {
        let mut path = vec![slot];
        while let Some(parent) = self.slots[path[path.len() - 1]].parent {
            path.push(parent);
        }
        path.reverse();
        path
    }
}

pub(super) struct Hit {
    pub(super) found: Found,
    pub(super) class: Class,
    pub(super) block: usize,
    pub(super) span: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Found {
    One(Value),
    Many(Vec<Value>),
}

pub(super) struct Row {
    pub(super) block: usize,
    pub(super) cells: Vec<Cell>,
}

pub(super) struct Cell {
    pub(super) child: usize,
    pub(super) value: Value,
    pub(super) span: Range<usize>,
}

struct Column {
    cell: usize,
    child: usize,
}

pub(super) struct Scan {
    pub(super) hits: Vec<Vec<Hit>>,
    pub(super) rows: Vec<Vec<Row>>,
}

pub(super) fn scan(
    fields: &Fields<'_>,
    blocks: &[TextBlock],
    decimal_comma: bool,
    interrupt: &Interrupt,
) -> Result<Scan, IndexError> {
    let mut reader = Reader {
        fields,
        decimal_comma,
        out: Scan {
            hits: fields.slots.iter().map(|_| Vec::new()).collect(),
            rows: fields.slots.iter().map(|_| Vec::new()).collect(),
        },
    };
    let mut section = vec![0];
    for (index, block) in blocks.iter().enumerate() {
        interrupt.check()?;
        reader.block(index, &block.text, &section);
        if block.kind == BlockKind::Heading {
            let words = label_words(&block.text);
            section = match fields.find(&section, &words) {
                Some((slot, _)) if matches!(fields.slots[slot].node.shape, Shape::Object(_)) => {
                    fields.path(slot)
                }
                _ => vec![0],
            };
        }
    }
    for slot in 0..fields.slots.len() {
        if reader.out.hits[slot].is_empty() {
            reader.fall_back(slot, blocks, interrupt)?;
        }
    }
    Ok(reader.out)
}

struct Reader<'f, 's> {
    fields: &'f Fields<'s>,
    decimal_comma: bool,
    out: Scan,
}

impl Reader<'_, '_> {
    fn block(&mut self, index: usize, text: &str, section: &[usize]) {
        let mut scopes = section.to_vec();
        let mut pending: Option<(usize, Class)> = None;
        let mut table: Vec<Vec<Range<usize>>> = Vec::new();
        let mut offset = 0;
        for line in text.split('\n') {
            let start = offset;
            offset += line.len() + 1;
            if is_rule(line) {
                continue;
            }
            let cells = cells(line, start);
            let filled: Vec<Range<usize>> = cells
                .iter()
                .filter(|cell| !cell.is_empty())
                .flat_map(|cell| self.split_at_field_labels(&scopes, text, cell.clone()))
                .collect();
            if cells.len() >= 2 {
                table.push(cells);
            } else {
                self.table(index, text, &std::mem::take(&mut table));
            }
            if let Some((slot, class)) = pending.take()
                && let [only] = filled.as_slice()
                && label_value(&text[only.clone()]).is_none()
            {
                self.value(slot, class, index, text, only.clone());
                continue;
            }
            let mut labelled = false;
            let mut next = 0;
            while let Some(cell) = filled.get(next) {
                next += 1;
                let Some((label, value)) = label_value(&text[cell.clone()]) else {
                    continue;
                };
                labelled = true;
                let label = cell.start + label.start..cell.start + label.end;
                let mut value = cell.start + value.start..cell.start + value.end;
                if value.is_empty()
                    && let Some(after) = filled.get(next)
                    && label_value(&text[after.clone()]).is_none()
                {
                    value = after.clone();
                    next += 1;
                }
                let Some((slot, class)) = self.find(&scopes, &text[label]) else {
                    if value.is_empty() {
                        scopes = section.to_vec();
                    }
                    continue;
                };
                if !value.is_empty() {
                    self.value(slot, class, index, text, value);
                } else if matches!(self.fields.slots[slot].node.shape, Shape::Object(_)) {
                    scopes = self.fields.path(slot);
                } else {
                    pending = Some((slot, class));
                }
            }
            match filled.as_slice() {
                _ if labelled => {}
                [.., label, value] => {
                    if let Some((slot, class)) = self.find(&scopes, &text[label.clone()]) {
                        self.value(slot, class, index, text, value.clone());
                    }
                }
                [only] => match self.find(&scopes, &text[only.clone()]) {
                    Some((slot, Class::Exact))
                        if matches!(self.fields.slots[slot].node.shape, Shape::Object(_)) =>
                    {
                        scopes = self.fields.path(slot);
                    }
                    _ => self.sentences(index, text, only.clone(), &scopes),
                },
                [] => {}
            }
        }
        self.table(index, text, &table);
    }

    fn split_at_field_labels(
        &self,
        scopes: &[usize],
        text: &str,
        cell: Range<usize>,
    ) -> Vec<Range<usize>> {
        let body = &text[cell.clone()];
        let words = words(body);
        let mut starts = vec![0];
        let mut last_label = None;
        for (index, word) in words.iter().enumerate() {
            let Some(label_end) = body[word.clone()]
                .strip_suffix([':', '\u{FF1A}'])
                .map(|label| word.start + label.len())
            else {
                continue;
            };
            let Some(previous) = last_label else {
                last_label = Some(index);
                continue;
            };
            let first = (previous + 2).max((index + 1).saturating_sub(MAX_LABEL_WORDS));
            let longest = (first..=index).find(|&start| {
                body[words[start].clone()].starts_with(char::is_alphabetic)
                    && matches!(
                        self.find(scopes, &body[words[start].start..label_end]),
                        Some((_, Class::Exact))
                    )
            });
            if let Some(start) = longest {
                starts.push(words[start].start);
                last_label = Some(index);
            }
        }
        starts.push(body.len());
        starts
            .windows(2)
            .map(|part| {
                cell.start + part[0]..cell.start + part[0] + body[part[0]..part[1]].trim_end().len()
            })
            .collect()
    }

    fn find(&self, scopes: &[usize], label: &str) -> Option<(usize, Class)> {
        if label.len() > MAX_LABEL_BYTES {
            return None;
        }
        let words = label_words(label);
        if words.is_empty() || words.len() > MAX_LABEL_WORDS {
            return None;
        }
        self.fields.find(scopes, &words)
    }

    fn value(&mut self, slot: usize, class: Class, block: usize, text: &str, span: Range<usize>) {
        let found = match &self.fields.slots[slot].node.shape {
            Shape::Scalar(scalar) => value::parse(scalar, &text[span.clone()], self.decimal_comma)
                .map(|(value, part)| {
                    (
                        Found::One(value),
                        span.start + part.start..span.start + part.end,
                    )
                }),
            Shape::Array(item) => match &item.shape {
                Shape::Scalar(scalar) => self.list(scalar, text, span),
                _ => None,
            },
            Shape::Object(_) => None,
        };
        if let Some((found, span)) = found {
            self.hit(
                slot,
                Hit {
                    found,
                    class,
                    block,
                    span,
                },
            );
        }
    }

    fn hit(&mut self, slot: usize, hit: Hit) {
        let hits = &mut self.out.hits[slot];
        if hits.len() < MAX_HITS {
            hits.push(hit);
        }
    }

    fn list(
        &self,
        scalar: &Scalar,
        text: &str,
        span: Range<usize>,
    ) -> Option<(Found, Range<usize>)> {
        let inner = value::trimmed(&text[span.clone()], false);
        let span = span.start + inner.start..span.start + inner.end;
        let mut values = Vec::new();
        let mut start = span.start;
        let body = &text[span.clone()];
        let mut parts: Vec<Range<usize>> = Vec::new();
        for (at, mark) in body.match_indices([',', ';']) {
            if body[at + mark.len()..].starts_with(char::is_whitespace) {
                parts.push(start..span.start + at);
                start = span.start + at + mark.len();
            }
        }
        parts.push(start..span.end);
        for part in parts {
            let (value, inner) = value::parse(scalar, &text[part.clone()], self.decimal_comma)?;
            if inner.len() != value::trimmed(&text[part], scalar.kind != Kind::String).len() {
                return None;
            }
            values.push(value);
        }
        Some((Found::Many(values), span))
    }

    fn sentences(&mut self, block: usize, text: &str, line: Range<usize>, scopes: &[usize]) {
        for sentence in sentences(&text[line.clone()]) {
            let sentence = line.start + sentence.start..line.start + sentence.end;
            self.sentence(block, text, sentence, scopes);
        }
    }

    fn sentence(&mut self, block: usize, text: &str, sentence: Range<usize>, scopes: &[usize]) {
        let words: Vec<Range<usize>> = words(&text[sentence.clone()])
            .into_iter()
            .map(|word| sentence.start + word.start..sentence.start + word.end)
            .collect();
        let first = usize::from(
            words
                .first()
                .is_some_and(|word| LEADING_WORDS.contains(&fold(&text[word.clone()]).as_str())),
        );
        let last = words.len().saturating_sub(1).min(first + MAX_LABEL_WORDS);
        for end in (first + 1..=last).rev() {
            let label = words[first].start..words[end - 1].end;
            let Some((slot, Class::Exact)) = self.find(scopes, &text[label]) else {
                continue;
            };
            let Shape::Scalar(scalar) = &self.fields.slots[slot].node.shape else {
                continue;
            };
            if scalar.kind == Kind::String && scalar.pattern.is_none() && scalar.choices.is_empty()
            {
                continue;
            }
            let mut rest = words[end].start..sentence.end;
            let tail = &text[rest.clone()];
            if let Some(link) = LINKS.iter().find(|link| {
                tail.get(..link.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(link))
                    && tail[link.len()..].starts_with(char::is_whitespace)
            }) {
                rest.start += link.len();
            }
            let whole = value::trimmed(&text[rest.clone()], true);
            if let Some((value, part)) =
                value::parse(scalar, &text[rest.clone()], self.decimal_comma)
                && part.start == whole.start
                && (part.end == whole.end
                    || value::is_remark(&text[rest.start + part.end..rest.start + whole.end]))
            {
                let span = rest.start + part.start..rest.start + part.end;
                self.hit(
                    slot,
                    Hit {
                        found: Found::One(value),
                        class: Class::Exact,
                        block,
                        span,
                    },
                );
                return;
            }
        }
    }

    fn table(&mut self, block: usize, text: &str, rows: &[Vec<Range<usize>>]) {
        let [header, body @ ..] = rows else {
            return;
        };
        if body.is_empty() {
            return;
        }
        let mut best: Option<(usize, Vec<Column>)> = None;
        let mut tied = false;
        for &slot in &self.fields.tables {
            let Some(columns) = self.columns(slot, text, header) else {
                continue;
            };
            match &best {
                Some((_, kept)) if kept.len() > columns.len() => {}
                Some((_, kept)) if kept.len() == columns.len() => tied = true,
                _ => {
                    tied = false;
                    best = Some((slot, columns));
                }
            }
        }
        let Some((slot, columns)) = best.filter(|_| !tied) else {
            return;
        };
        let Shape::Array(item) = &self.fields.slots[slot].node.shape else {
            return;
        };
        let Shape::Object(children) = &item.shape else {
            return;
        };
        for row in body.iter().filter(|row| row.len() == header.len()) {
            let mut cells = Vec::new();
            let mut fits = true;
            for &Column { cell, child } in &columns {
                let span = row[cell].clone();
                if span.is_empty() {
                    continue;
                }
                let Shape::Scalar(scalar) = &children[child].shape else {
                    continue;
                };
                match value::parse(scalar, &text[span.clone()], self.decimal_comma) {
                    Some((value, part)) => cells.push(Cell {
                        child,
                        value,
                        span: span.start + part.start..span.start + part.end,
                    }),
                    None => fits = false,
                }
            }
            let complete = children.iter().enumerate().all(|(child, node)| {
                !node.required || cells.iter().any(|cell| cell.child == child)
            });
            let rows = &mut self.out.rows[slot];
            if fits && complete && !cells.is_empty() && rows.len() < MAX_ROWS {
                rows.push(Row { block, cells });
            }
        }
    }

    fn columns(&self, slot: usize, text: &str, header: &[Range<usize>]) -> Option<Vec<Column>> {
        let Shape::Array(item) = &self.fields.slots[slot].node.shape else {
            return None;
        };
        let Shape::Object(children) = &item.shape else {
            return None;
        };
        let scalars: Vec<usize> = (0..children.len())
            .filter(|&child| matches!(children[child].shape, Shape::Scalar(_)))
            .collect();
        let mut columns: Vec<Column> = Vec::new();
        for (cell, span) in header.iter().enumerate() {
            let words = label_words(&text[span.clone()]);
            if words.is_empty() || words.len() > MAX_LABEL_WORDS {
                continue;
            }
            let named: Vec<(usize, bool)> = scalars
                .iter()
                .filter_map(|&child| {
                    children[child].labels.iter().find_map(|label| {
                        if words.concat() == label.concat() {
                            Some((child, true))
                        } else {
                            words.ends_with(label).then_some((child, false))
                        }
                    })
                })
                .collect();
            let exact: Vec<usize> = named.iter().filter(|n| n.1).map(|n| n.0).collect();
            let pick = match (exact.as_slice(), named.as_slice()) {
                ([child], _) => Some(*child),
                ([], [(child, false)]) => Some(*child),
                _ => None,
            };
            if let Some(child) = pick
                && !columns.iter().any(|column| column.child == child)
            {
                columns.push(Column { cell, child });
            }
        }
        let required = scalars
            .iter()
            .filter(|&&child| children[child].required)
            .all(|&child| columns.iter().any(|column| column.child == child));
        let enough = columns.len() >= scalars.len().clamp(1, MIN_TABLE_COLUMNS);
        (required && enough).then_some(columns)
    }

    fn fall_back(
        &mut self,
        slot: usize,
        blocks: &[TextBlock],
        interrupt: &Interrupt,
    ) -> Result<(), IndexError> {
        let Shape::Scalar(scalar) = &self.fields.slots[slot].node.shape else {
            return Ok(());
        };
        if scalar.kind != Kind::String || (scalar.pattern.is_none() && scalar.choices.is_empty()) {
            return Ok(());
        }
        let mut hits: Vec<Hit> = Vec::new();
        for (index, block) in blocks.iter().enumerate() {
            interrupt.check()?;
            let text = &block.text;
            let spans: Vec<Range<usize>> = match &scalar.pattern {
                Some(pattern) => pattern.find_words(text),
                None => scalar
                    .choices
                    .iter()
                    .flat_map(|choice| whole_words(text, choice))
                    .collect(),
            };
            for span in spans {
                if let Some((value, part)) = value::parse(scalar, &text[span.clone()], false)
                    && part.len() == span.len()
                    && hits.len() < MAX_HITS
                {
                    hits.push(Hit {
                        found: Found::One(value),
                        class: Class::Scan,
                        block: index,
                        span,
                    });
                }
            }
        }
        if hits.iter().all(|hit| hit.found == hits[0].found) {
            self.out.hits[slot] = hits;
        }
        Ok(())
    }
}

fn cells(line: &str, start: usize) -> Vec<Range<usize>> {
    let mut raw: Vec<Range<usize>> = Vec::new();
    if line.contains('|') {
        let mut from = 0;
        for (at, _) in line.match_indices('|') {
            raw.push(from..at);
            from = at + 1;
        }
        raw.push(from..line.len());
        let trimmed = line.trim();
        if trimmed.starts_with('|')
            && raw
                .first()
                .is_some_and(|cell| line[cell.clone()].trim().is_empty())
        {
            raw.remove(0);
        }
        if trimmed.ends_with('|')
            && raw
                .last()
                .is_some_and(|cell| line[cell.clone()].trim().is_empty())
        {
            raw.pop();
        }
    } else if line.contains('\t') {
        let mut from = 0;
        for (at, _) in line.match_indices('\t') {
            raw.push(from..at);
            from = at + 1;
        }
        raw.push(from..line.len());
    } else {
        let mut from = 0;
        let mut at = 0;
        let bytes = line.as_bytes();
        while at < bytes.len() {
            if bytes[at] == b' ' && bytes.get(at + 1) == Some(&b' ') {
                raw.push(from..at);
                while bytes.get(at) == Some(&b' ') {
                    at += 1;
                }
                from = at;
            } else {
                at += 1;
            }
        }
        raw.push(from..line.len());
        raw.retain(|cell| !line[cell.clone()].trim().is_empty());
    }
    raw.into_iter()
        .map(|cell| {
            let text = &line[cell.clone()];
            let lead = text.len() - text.trim_start().len();
            let end = cell.start + text.trim_end().len();
            start + (cell.start + lead).min(end)..start + end
        })
        .collect()
}

fn is_rule(line: &str) -> bool {
    let line = line.trim();
    line.contains(['-', '='])
        && line.len() >= 3
        && line
            .chars()
            .all(|c| matches!(c, '-' | '=' | ':' | '|' | '+' | ' ' | '\t'))
}

fn label_value(cell: &str) -> Option<(Range<usize>, Range<usize>)> {
    let (at, colon) = cell.char_indices().find(|&(at, c)| {
        (c == ':'
            && cell[at + 1..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace))
            || c == '\u{FF1A}'
    })?;
    let label = cell[..at].trim_end();
    if label.is_empty() || label.len() > MAX_LABEL_BYTES || !label.contains(char::is_alphabetic) {
        return None;
    }
    let value_start = at + colon.len_utf8();
    let value = &cell[value_start..];
    let lead = value.len() - value.trim_start().len();
    Some((
        0..label.len(),
        value_start + lead..value_start + value.trim_end().len(),
    ))
}

fn sentences(line: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    for (at, mark) in line.char_indices() {
        match mark {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            '.' | ';' | '!' | '?' if depth == 0 => {
                let after = &line[at + 1..];
                let next = after.trim_start();
                if after.starts_with(' ') && next.starts_with(char::is_uppercase) {
                    out.push(start..at + 1);
                    start = line.len() - next.len();
                }
            }
            _ => {}
        }
    }
    out.push(start..line.len());
    out
}

fn words(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = None;
    for (at, c) in text.char_indices() {
        match (c.is_whitespace(), start) {
            (true, Some(from)) => {
                out.push(from..at);
                start = None;
            }
            (false, None) => start = Some(at),
            _ => {}
        }
    }
    if let Some(from) = start {
        out.push(from..text.len());
    }
    out
}

fn whole_words(text: &str, word: &str) -> Vec<Range<usize>> {
    let lower = text.to_lowercase();
    let needle = word.to_lowercase();
    if needle.is_empty() || lower.len() != text.len() {
        return Vec::new();
    }
    lower
        .match_indices(&needle)
        .map(|(at, _)| at..at + needle.len())
        .filter(|span| {
            !text[..span.start].ends_with(char::is_alphanumeric)
                && !text[span.end..].starts_with(char::is_alphanumeric)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts<'a>(line: &'a str, cells: &[Range<usize>]) -> Vec<&'a str> {
        cells.iter().map(|cell| &line[cell.clone()]).collect()
    }

    #[test]
    fn lines_split_into_cells() {
        let line = "| Widget | 2 |  | 600.00 |";
        assert_eq!(texts(line, &cells(line, 0)), ["Widget", "2", "", "600.00"]);
        let line = "Invoice No: INV-1     Date:  2024-03-01";
        assert_eq!(
            texts(line, &cells(line, 0)),
            ["Invoice No: INV-1", "Date:", "2024-03-01"]
        );
        let line = "a\t\tb";
        assert_eq!(texts(line, &cells(line, 0)), ["a", "", "b"]);
        assert!(is_rule("|---|:---:|"));
        assert!(!is_rule("- item"));
    }

    #[test]
    fn labels_and_values_split_at_the_first_colon() {
        let cell = "Time: 10:30";
        let (label, value) = label_value(cell).unwrap();
        assert_eq!((&cell[label], &cell[value]), ("Time", "10:30"));
        assert!(label_value("see http://example.org").is_none());
        assert!(label_value("12: 30").is_none());
        let cell = "Bill To:";
        let (_, value) = label_value(cell).unwrap();
        assert!(value.is_empty());
    }

    #[test]
    fn sentences_split_before_capitals() {
        let line = "Due on Mar. 1, 2024. The Total is 5.";
        let parts: Vec<&str> = sentences(line).into_iter().map(|s| &line[s]).collect();
        assert_eq!(parts, ["Due on Mar. 1, 2024.", "The Total is 5."]);
        let line = "Total due 5 EUR (incl. VAT). Paid (by card. Visa)";
        let parts: Vec<&str> = sentences(line).into_iter().map(|s| &line[s]).collect();
        assert_eq!(
            parts,
            ["Total due 5 EUR (incl. VAT).", "Paid (by card. Visa)"]
        );
    }
}
