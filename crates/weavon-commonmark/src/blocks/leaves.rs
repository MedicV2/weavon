use weavon_ast::{Attr, Text};
use weavon_core::shared::text_from;

use super::{CodeBlockData, Content, Kind, Parser, Start, TableData};
use crate::attrs;
use crate::inlines::LinkDef;
use crate::scan::{
    is_space_or_tab, normalize_label_cow, scan_closing_tag, scan_link_destination, scan_link_label,
    scan_link_title, scan_open_tag, skip_spnl, unescape, unescape_destination_str, unescape_str,
};
use crate::sourcepos::{BlockPos, Point};
pub(super) use weavon_commonmark_cold::leaves::{
    ParsedCell, cell_positions, html_block_ends, parse_cells, parse_dividers,
};

fn trailing_attributes(content: &str) -> (&str, Option<attrs::Pairs>) {
    weavon_commonmark_cold::leaves::trailing_attributes(content, unescape)
}

impl Parser<'_> {
    pub(super) fn start_atx_heading(&mut self) -> Start {
        if self.indented {
            return Start::None;
        }
        let Some(level) = atx_level(self.rest()) else {
            return Start::None;
        };
        self.advance_next_nonspace();
        self.advance_offset(level, false);
        self.close_unmatched_blocks();
        let raw = self.line.get(self.offset..).unwrap_or("");
        let stripped = strip_closing_hashes(raw);
        let mut attr = Attr::default();
        let content = if self.config.attributes {
            let (rest, pairs) = trailing_attributes(stripped);
            if let Some(pairs) = pairs {
                let inner = strip_closing_hashes(rest);
                if !inner.trim().is_empty() {
                    attr = attrs::merge(pairs, Attr::default());
                }
                Content::Owned(text_from(inner))
            } else {
                let start = self.line_start + self.offset;
                Content::from_slice(start, start + stripped.len(), self.full)
            }
        } else {
            let start = self.line_start + self.offset;
            Content::from_slice(start, start + stripped.len(), self.full)
        };
        let index = self.add_child(Kind::Heading {
            level: level as i64,
            setext: false,
        });
        self.anchor_content(index, self.offset);
        if let Some(node) = self.nodes.get_mut(index) {
            node.content = content;
            node.set_attr(attr);
        }
        self.close_unmatched_blocks();
        self.add_empty_paragraph();
        Start::Consumed
    }

    /// No-op in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->: EOF terminates blocks directly without adding a
    /// trailing empty paragraph.
    pub(super) fn add_empty_paragraph(&mut self) {}

    pub(super) fn start_fenced_code(&mut self) -> Start {
        if self.indented {
            return Start::None;
        }
        let rest = self.rest();
        let fence_char = match rest.as_bytes().first() {
            Some(&c @ (b'`' | b'~')) => c,
            _ => return Start::None,
        };
        let fence_len = rest.bytes().take_while(|&b| b == fence_char).count();
        if fence_len < 3 {
            return Start::None;
        }
        let info = rest.get(fence_len..).unwrap_or("");
        if fence_char == b'`' && info.contains('`') {
            return Start::None;
        }
        let info = text_from(info.trim_matches([' ', '\t']));
        self.close_unmatched_blocks();
        let fence_offset = self.indent;
        let ci = self.code_blocks.len();
        self.code_blocks.push(CodeBlockData {
            fenced: true,
            fence_char,
            fence_len,
            fence_offset,
            info,
        });
        self.add_child(Kind::CodeBlock(ci));
        Start::Consumed
    }

    pub(super) fn start_html_block(&mut self, container: usize) -> Start {
        if self.indented || self.byte(self.next_nonspace) != b'<' {
            return Start::None;
        }
        let Some(kind) = html_block_start(self.rest()) else {
            return Start::None;
        };
        if kind == 7 && matches!(self.kind(container), Kind::Paragraph) {
            return Start::None;
        }
        self.close_unmatched_blocks();
        self.add_child(Kind::HtmlBlock(kind));
        Start::Leaf
    }

    pub(super) fn start_setext_heading(&mut self, container: usize) -> Start {
        if self.indented || !matches!(self.kind(container), Kind::Paragraph) {
            return Start::None;
        }
        let rest = self.rest();
        let level = match rest.as_bytes().first() {
            Some(b'=') => 1,
            Some(b'-') => 2,
            _ => return Start::None,
        };
        let marker = if level == 1 { b'=' } else { b'-' };
        let run = rest.bytes().take_while(|&b| b == marker).count();
        if !rest
            .get(run..)
            .is_some_and(|r| r.bytes().all(is_space_or_tab))
        {
            return Start::None;
        }
        self.close_unmatched_blocks();
        let content = self
            .nodes
            .get_mut(container)
            .map(|n| std::mem::take(&mut n.content))
            .unwrap_or_default();
        let original_len = content.len();
        let content = self.extract_refs(container, content.as_str(self.full));
        if let Some(node) = self.nodes.get_mut(container) {
            node.content_origin += original_len - content.len();
        }
        if content.trim().is_empty() {
            if let Some(node) = self.nodes.get_mut(container) {
                node.content = Content::Owned(Text::from(content));
            }
            return Start::None;
        }
        let mut content = content;
        let mut attr = Attr::default();
        if self.config.attributes {
            let trimmed = content.trim_end().to_owned();
            let (rest, pairs) = trailing_attributes(&trimmed);
            if let Some(pairs) = pairs {
                attr = attrs::merge(pairs, Attr::default());
                content = rest.to_owned();
            }
        }
        let marker = self
            .config
            .sourcepos
            .then(|| self.point(self.next_nonspace));
        self.record_line(container, self.next_nonspace);
        if let Some(node) = self.nodes.get_mut(container) {
            if let Some(marker) = marker {
                node.source
                    .get_or_insert_with(|| Box::new(BlockPos::default()))
                    .marker = Some(marker);
            }
            node.kind = Kind::Heading {
                level,
                setext: true,
            };
            node.content = Content::Owned(Text::from(content));
            node.set_attr(attr);
        }
        self.offset = self.line.len();
        Start::Leaf
    }

    pub(super) fn start_thematic_break(&mut self) -> Start {
        if self.indented {
            return Start::None;
        }
        let last_other = *self.last_other.get_or_insert_with(|| {
            self.line
                .bytes()
                .rposition(|b| !matches!(b, b' ' | b'\t' | b'*' | b'-' | b'_'))
        });
        let other_after = last_other.is_some_and(|i| i >= self.next_nonspace);
        if other_after || !is_thematic_break(self.rest()) {
            return Start::None;
        }
        self.close_unmatched_blocks();
        self.add_child(Kind::ThematicBreak);
        self.offset = self.line.len();
        Start::Leaf
    }

    pub(super) fn start_table(&mut self, container: usize) -> Start {
        if self.indented || !matches!(self.kind(container), Kind::Paragraph) {
            return Start::None;
        }
        let Some(aligns) = parse_dividers(self.rest()) else {
            return Start::None;
        };
        let Some(node) = self.nodes.get(container) else {
            return Start::None;
        };
        let header_line = node.content.as_str(self.full).trim_end_matches('\n');
        if header_line.contains('\n') {
            return Start::None;
        }
        let Some(mut header) = parse_cells(header_line, self.config.sourcepos) else {
            return Start::None;
        };
        if header.len() != aligns.len() {
            return Start::None;
        }
        let positions = if self.config.sourcepos {
            let origin = node
                .source
                .as_deref()
                .and_then(|s| s.anchors.first())
                .map_or(Point::default(), |a| a.point);
            vec![cell_positions(header_line, &mut header, origin)]
        } else {
            Vec::new()
        };
        self.close_unmatched_blocks();
        let table = self.tables.len();
        let marker = self
            .config
            .sourcepos
            .then(|| self.point(self.next_nonspace));
        self.record_line(container, self.next_nonspace);
        self.tables.push(TableData {
            aligns,
            header: header.into_iter().map(|cell| cell.text).collect(),
            rows: Vec::new(),
            positions,
            cells: 0,
        });
        if let Some(node) = self.nodes.get_mut(container) {
            node.kind = Kind::Table(table);
            if let Some(marker) = marker {
                node.source
                    .get_or_insert_with(|| Box::new(BlockPos::default()))
                    .marker = Some(marker);
            }
            node.content.clear();
        }
        Start::Consumed
    }

    /// The cells of this line as a table row. The parser removes at most 3 spaces
    /// before a row, so a fourth space is an empty cell before the first `|`
    /// (`pCells` in `Commonmark/Extensions/PipeTable.hs`).
    pub(super) fn table_row(&self) -> Option<Vec<ParsedCell>> {
        let line = self.rest();
        let lead = self.indent >= 4 && line.starts_with('|');
        let mut cells = match parse_cells(line, self.config.sourcepos) {
            Some(cells) => cells,
            None if lead && line.trim_matches([' ', '\t']) == "|" => Vec::new(),
            None => return None,
        };
        if lead {
            cells.insert(0, ParsedCell::default());
        }
        Some(cells)
    }

    pub(super) fn add_table_row(&mut self, container: usize) {
        let mut cells = self
            .pending_table_row
            .take()
            .or_else(|| self.table_row())
            .unwrap_or_default();
        let positions = self
            .config
            .sourcepos
            .then(|| cell_positions(self.rest(), &mut cells, self.point(self.next_nonspace)));
        if let Kind::Table(table) = *self.kind(container)
            && let Some(data) = self.tables.get_mut(table)
        {
            cells.truncate(data.aligns.len());
            data.cells += cells.len();
            let mut row: Vec<_> = cells.into_iter().map(|cell| cell.text).collect();
            row.resize_with(data.aligns.len(), Text::default);
            data.rows.push(row);
            if let Some(positions) = positions {
                data.positions.push(positions);
            }
        }
    }

    pub(super) fn start_indented_code(&mut self) -> Start {
        if !self.indented || matches!(self.kind(self.tip), Kind::Paragraph) || self.blank {
            return Start::None;
        }
        self.advance_offset(4, true);
        self.close_unmatched_blocks();
        let ci = self.code_blocks.len();
        self.code_blocks.push(CodeBlockData {
            fenced: false,
            fence_char: 0,
            fence_len: 0,
            fence_offset: 0,
            info: Text::default(),
        });
        self.add_child(Kind::CodeBlock(ci));
        Start::Leaf
    }
}

pub(super) fn accepts_lines(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::Paragraph | Kind::CodeBlock { .. } | Kind::HtmlBlock(_) | Kind::Table(_)
    )
}

fn atx_level(rest: &str) -> Option<usize> {
    let level = rest.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    match rest.as_bytes().get(level) {
        None | Some(b' ' | b'\t') => Some(level),
        _ => None,
    }
}

fn strip_closing_hashes(content: &str) -> &str {
    let trimmed = content.trim_end_matches([' ', '\t']);
    let without = trimmed.trim_end_matches('#');
    if without.len() == trimmed.len() {
        return trimmed;
    }
    if without.is_empty() {
        return "";
    }
    if without.ends_with([' ', '\t']) {
        return without.trim_end_matches([' ', '\t']);
    }
    trimmed
}

fn is_thematic_break(rest: &str) -> bool {
    let mut marker = None;
    let mut count = 0;
    for b in rest.bytes() {
        match b {
            b' ' | b'\t' => {}
            b'*' | b'-' | b'_' => {
                if marker.is_some_and(|m| m != b) {
                    return false;
                }
                marker = Some(b);
                count += 1;
            }
            _ => return false,
        }
    }
    count >= 3
}

fn html_block_start(rest: &str) -> Option<u8> {
    weavon_commonmark_cold::leaves::html_block_start(rest, scan_open_tag, scan_closing_tag)
}

/// Parses a link reference definition at the start of `s`.
pub(super) fn parse_reference(text: &str, attributes: bool) -> Option<(usize, Text, LinkDef)> {
    let s = text.as_bytes();
    let label_end = scan_link_label(s, 0)?;
    if s.get(label_end) != Some(&b':') {
        return None;
    }
    let raw_label = text.get(1..label_end - 1)?;
    let p = skip_spnl(s, label_end + 1);
    let (dest_end, dest) = scan_link_destination(s, p)?;
    if dest_end == p && s.get(p) != Some(&b'<') {
        return None;
    }
    let before_title = dest_end;
    let q = skip_spnl(s, before_title);
    let at_line_end = |pos: usize| -> Option<usize> {
        let mut p = pos;
        while s.get(p).is_some_and(|&b| is_space_or_tab(b)) {
            p += 1;
        }
        match s.get(p) {
            None => Some(p),
            Some(b'\n') => Some(p + 1),
            _ => None,
        }
    };
    let with_attrs = |pos: usize| -> Option<(usize, attrs::Pairs)> {
        if let Some(e) = at_line_end(pos) {
            return Some((e, Vec::new()));
        }
        if !attributes {
            return None;
        }
        let mut p = pos;
        while s.get(p).is_some_and(|&b| is_space_or_tab(b)) {
            p += 1;
        }
        let (attr_end, pairs) = attrs::parse_attributes(text, p)?;
        at_line_end(attr_end).map(|e| (e, pairs))
    };
    let mut title = Text::default();
    let mut found = None;
    if q != before_title
        && let Some((title_end, raw)) = scan_link_title(s, q)
        && let Some(e) = with_attrs(title_end)
    {
        title = match std::str::from_utf8(raw) {
            Ok(raw_str) => text_from(unescape_str(raw_str).as_ref()),
            Err(_) => Text::from(unescape(raw)),
        };
        found = Some(e);
    }
    let (end, pairs) = match found {
        Some(e) => e,
        None => with_attrs(before_title)?,
    };
    let label = text_from(normalize_label_cow(raw_label).as_ref());
    if label.is_empty() {
        return None;
    }
    let url = match std::str::from_utf8(dest) {
        Ok(dest_str) => text_from(unescape_destination_str(dest_str).as_ref()),
        Err(_) => Text::from(crate::scan::unescape_destination(dest)),
    };
    Some((
        end,
        label,
        LinkDef {
            url,
            title,
            attr: attrs::merge(pairs, Attr::default()),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::Align;

    #[test]
    fn table_rows() {
        let texts =
            |cells: Vec<ParsedCell>| cells.into_iter().map(|cell| cell.text).collect::<Vec<_>>();
        assert_eq!(
            parse_cells("| a | b \\| c |", false).map(texts),
            Some(vec![Text::from("a"), Text::from("b | c")])
        );
        assert_eq!(
            parse_cells("a|b", false).map(texts),
            Some(vec![Text::from("a"), Text::from("b")])
        );
        assert!(parse_cells("ab", false).is_none());
        assert_eq!(
            parse_dividers("|:-|-:|:-:|-|"),
            Some(vec![
                Align::Left,
                Align::Right,
                Align::Center,
                Align::Default
            ])
        );
        assert_eq!(parse_dividers("--"), None);
        assert_eq!(parse_dividers("-|x"), None);
    }

    #[test]
    fn small_scanners() {
        assert_eq!(strip_closing_hashes("a ##"), "a");
        assert_eq!(strip_closing_hashes("a#"), "a#");
        assert_eq!(strip_closing_hashes("##"), "");
        assert!(is_thematic_break(" - - -"));
        assert!(!is_thematic_break("-*-"));
        assert_eq!(html_block_start("<div>"), Some(6));
        assert_eq!(html_block_start("<a href=\"x\">"), Some(7));
        assert_eq!(html_block_start("<a href=\"x\"> b"), None);
        assert!(html_block_ends(2, "x -->"));
    }
}
