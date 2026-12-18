use super::*;

impl<'c> Parser<'c> {
    #[inline]
    fn find_next_nonspace(&mut self) {
        let bytes = self.line.as_bytes();
        let mut i = self.offset;
        if i >= bytes.len() {
            crate::steps::add(1);
            self.blank = true;
            self.next_nonspace = i;
            self.next_nonspace_column = self.column;
            self.indent = 0;
            self.indented = false;
            return;
        }
        let first = bytes[i];
        if first != b' ' && first != b'\t' {
            crate::steps::add(1);
            self.blank = false;
            self.next_nonspace = i;
            self.next_nonspace_column = self.column;
            self.indent = 0;
            self.indented = false;
            return;
        }
        if let Some((start, end)) = self.spaces
            && start <= i
            && i <= end
        {
            self.blank = end >= bytes.len();
            self.next_nonspace = end;
            self.next_nonspace_column = self.column + (end - i);
            self.indent = end - i;
            self.indented = self.indent >= 4;
            return;
        }
        let mut cols = self.column;
        let mut tab = false;
        while i < bytes.len() {
            crate::steps::add(1);
            match bytes[i] {
                b' ' => {
                    i += 1;
                    cols += 1;
                }
                b'\t' => {
                    i += 1;
                    cols += 4 - cols % 4;
                    tab = true;
                }
                _ => break,
            }
        }
        if !tab && !self.partially_consumed_tab {
            self.spaces = Some((self.offset, i));
        }
        self.blank = i >= bytes.len();
        self.next_nonspace = i;
        self.next_nonspace_column = cols;
        self.indent = cols - self.column;
        self.indented = self.indent >= 4;
    }

    pub(super) fn advance_next_nonspace(&mut self) {
        self.offset = self.next_nonspace;
        self.column = self.next_nonspace_column;
        self.partially_consumed_tab = false;
    }

    pub(super) fn advance_offset(&mut self, mut count: usize, columns: bool) {
        while count > 0 && self.offset < self.line.len() {
            if self.byte(self.offset) == b'\t' {
                let to_tab = 4 - self.column % 4;
                if columns {
                    self.partially_consumed_tab = to_tab > count;
                    let advance = to_tab.min(count);
                    self.column += advance;
                    if !self.partially_consumed_tab {
                        self.offset += 1;
                    }
                    count -= advance;
                } else {
                    self.partially_consumed_tab = false;
                    self.column += to_tab;
                    self.offset += 1;
                    count -= 1;
                }
            } else {
                self.partially_consumed_tab = false;
                self.offset += 1;
                self.column += 1;
                count -= 1;
            }
        }
    }

    pub(super) fn rest(&self) -> &str {
        self.line.get(self.next_nonspace..).unwrap_or("")
    }

    pub(super) fn point(&self, byte: usize) -> Point {
        let col = self.line_columns.get(byte).copied().unwrap_or(byte + 1);
        Point {
            line: self.line_number + self.config.line_offset,
            col,
        }
    }

    pub(super) fn incorporate_line(&mut self, line: &'c str) {
        if self.begin_line(line) == LineStart::Skipped {
            return;
        }
        let Some(container) = self.match_containers() else {
            return;
        };
        self.all_closed = container == self.oldtip;
        self.last_matched_container = container;
        // Fast path: continuing an open paragraph with an unindented non-special line.
        if self.all_closed
            && !self.blank
            && !self.indented
            && matches!(self.kind(container), Kind::Paragraph)
            && !self.config.block_special[usize::from(self.byte(self.next_nonspace))]
        {
            self.advance_next_nonspace();
            let line = self.line_number;
            if let Some(node) = self.nodes.get_mut(container) {
                node.last_line_blank = false;
                node.blank_line = line;
            }
            self.add_line();
            return;
        }
        let Some(container) = self.open_new_blocks(container) else {
            return;
        };
        self.add_text_to_tip(container);
    }

    #[inline(always)]
    fn begin_line(&mut self, line: &'c str) -> LineStart {
        if self.skip_lines > 0 {
            self.skip_lines -= 1;
            self.line_number += 1;
            return LineStart::Skipped;
        }
        if std::mem::take(&mut self.skip_blank_line) && line.bytes().all(is_space_or_tab) {
            self.line_number += 1;
            return LineStart::Skipped;
        }
        self.line = line;
        self.line_columns.clear();
        if self.config.positions && (!line.is_ascii() || line.contains('\t')) {
            self.line_columns.resize(line.len() + 1, 0);
            let mut col = 1;
            for (offset, ch) in line.char_indices() {
                *self.line_columns.at_mut(offset) = col;
                col += if ch == '\t' { 4 - (col - 1) % 4 } else { 1 };
            }
            *self.line_columns.at_mut(line.len()) = col;
        }
        crate::steps::add(1 + line.len() as u64 / 64);
        self.spaces = None;
        self.last_other = None;
        self.pending_table_row = None;
        self.offset = 0;
        self.column = 0;
        self.blank = false;
        self.partially_consumed_tab = false;
        self.line_number += 1;
        LineStart::Read
    }

    #[inline(always)]
    fn match_containers(&mut self) -> Option<usize> {
        let mut container = 0;
        self.oldtip = self.tip;
        while let Some(last) = self.last_child(container) {
            crate::steps::add(1);
            if !self.is_open(last) {
                break;
            }
            container = last;
            self.find_next_nonspace();
            if matches!(self.kind(container), Kind::Div { .. }) {
                let target = self.div_close_target();
                let end = self.div_chain_end(container);
                let depth = |node: usize| self.nodes.get(node).map_or(0, |n| n.depth);
                match target {
                    Some(t) if depth(container) <= depth(t) && depth(t) <= depth(end) => {
                        container = t;
                    }
                    _ => {
                        if self.config.positions && self.offset > 0 {
                            let mut node = container;
                            loop {
                                self.record_line(node, self.offset);
                                if node == end {
                                    break;
                                }
                                let Some(next) = self.last_child(node) else {
                                    break;
                                };
                                node = next;
                            }
                        }
                        container = end;
                        continue;
                    }
                }
            }
            let content_start = match self.kind(container) {
                Kind::Paragraph | Kind::BlockQuote => self.next_nonspace,
                _ => self.offset,
            };
            match self.continue_block(container) {
                Continue::Matched => {
                    let start = match self.kind(container) {
                        Kind::CodeBlock { .. } => self.offset,
                        _ => content_start,
                    };
                    self.record_line(container, start);
                }
                Continue::NotMatched => {
                    container = self.parent(container);
                    break;
                }
                Continue::LineDone => return None,
            }
        }
        Some(container)
    }

    #[inline(always)]
    fn open_new_blocks(&mut self, mut container: usize) -> Option<usize> {
        let mut matched_leaf =
            !matches!(self.kind(container), Kind::Paragraph) && accepts_lines(self.kind(container));
        while !matched_leaf {
            self.find_next_nonspace();
            if !self.indented
                && !self.config.block_special[usize::from(self.byte(self.next_nonspace))]
            {
                self.advance_next_nonspace();
                break;
            }
            match self.try_starts(container) {
                Start::Container => container = self.tip,
                Start::Leaf => {
                    container = self.tip;
                    matched_leaf = true;
                }
                Start::Consumed => {
                    self.close_unmatched_blocks();
                    return None;
                }
                Start::None => {
                    self.advance_next_nonspace();
                    break;
                }
            }
        }
        Some(container)
    }

    #[inline(always)]
    fn add_text_to_tip(&mut self, container: usize) {
        if !self.all_closed && !self.blank && matches!(self.kind(self.tip), Kind::Paragraph) {
            self.add_line();
        } else {
            self.close_unmatched_blocks();
            let line = self.line_number;
            if self.blank
                && let Some(last) = self.last_child(container)
                && let Some(node) = self.nodes.get_mut(last)
            {
                node.last_line_blank = true;
                node.blank_line = line;
            }
            let (
                container_accepts_lines,
                is_table,
                is_block_quote_or_code_or_div,
                is_item,
                html_block_type,
            ) = match self.kind(container) {
                Kind::Paragraph => (true, false, false, false, None),
                Kind::CodeBlock(_) => (true, false, true, false, None),
                Kind::HtmlBlock(t) => (true, false, false, false, Some(*t)),
                Kind::Table(_) => (true, true, false, false, None),
                Kind::BlockQuote | Kind::Div { .. } => (false, false, true, false, None),
                Kind::Item(_) => (false, false, false, true, None),
                _ => (false, false, false, false, None),
            };
            // A block start on the line makes it no blank line (`maybeBlank` upstream).
            // Only `Item` and `List` containers ever inspect `blanks`.
            if self.blank
                && container == self.last_matched_container
                && (is_item || matches!(self.kind(container), Kind::List(_)))
                && let Some(node) = self.nodes.get_mut(container)
            {
                node.push_blank(line);
            }
            let last_line_blank = self.blank
                && !(is_block_quote_or_code_or_div
                    || (is_item
                        && self.nodes.get(container).is_some_and(|n| {
                            n.children.is_empty() && n.start_line == self.line_number
                        })));
            let line = self.line_number;
            if let Some(node) = self.nodes.get_mut(container) {
                node.last_line_blank = last_line_blank;
                node.blank_line = line;
            }
            if is_table {
                self.add_table_row(container);
            } else if container_accepts_lines {
                self.add_line();
                // On the first line of a comment, the end `-->` comes after `<!--`.
                let skip = if html_block_type == Some(2)
                    && self
                        .nodes
                        .get(container)
                        .is_some_and(|n| n.start_line == self.line_number)
                {
                    self.line
                        .get(self.offset..)
                        .and_then(|rest| rest.find("<!--"))
                        .map_or(self.offset, |at| self.offset + at + 4)
                } else {
                    self.offset
                };
                if let Some(t @ 1..=5) = html_block_type
                    && html_block_ends(t, self.line.get(skip..).unwrap_or(""))
                {
                    let continued = self
                        .nodes
                        .get(container)
                        .is_some_and(|n| n.start_line != self.line_number);
                    self.finalize(container);
                    // The end on a later line is a continuation, as the close of a fence.
                    if continued {
                        self.add_empty_paragraph();
                    }
                }
            } else if self.offset < self.line.len() && !self.blank {
                self.add_child(Kind::Paragraph);
                self.advance_next_nonspace();
                self.add_line();
            }
        }
    }

    fn try_starts(&mut self, container: usize) -> Start {
        if self.indented {
            return self.start_indented_code();
        }
        let config = self.config;
        match self.byte(self.next_nonspace) {
            b'{' => {
                if config.attributes {
                    return self.start_attributes(container);
                }
                Start::None
            }
            b'>' => self.start_block_quote(),
            b'#' => self.start_atx_heading(),
            b'`' => self.start_fenced_code(),
            b'~' => {
                let start = self.start_fenced_code();
                if start != Start::None {
                    return start;
                }
                if config.definition_lists {
                    return self.start_definition(container);
                }
                Start::None
            }
            b':' => {
                if config.fenced_divs {
                    let start = self.start_div();
                    if start != Start::None {
                        return start;
                    }
                }
                if config.definition_lists {
                    let start = self.start_definition(container);
                    if start != Start::None {
                        return start;
                    }
                }
                if config.pipe_tables {
                    return self.start_table(container);
                }
                Start::None
            }
            b'<' => self.start_html_block(container),
            b'=' => self.start_setext_heading(container),
            b'-' => {
                let start = self.start_setext_heading(container);
                if start != Start::None {
                    return start;
                }
                let start = self.start_thematic_break();
                if start != Start::None {
                    return start;
                }
                let start = self.start_list_item(container);
                if start != Start::None {
                    return start;
                }
                if config.pipe_tables {
                    return self.start_table(container);
                }
                Start::None
            }
            b'*' => {
                let start = self.start_thematic_break();
                if start != Start::None {
                    return start;
                }
                self.start_list_item(container)
            }
            b'_' => self.start_thematic_break(),
            b'[' => {
                if config.footnotes {
                    return self.start_footnote(container);
                }
                Start::None
            }
            b'|' => {
                if config.pipe_tables {
                    return self.start_table(container);
                }
                Start::None
            }
            b'+' | b'0'..=b'9' => self.start_list_item(container),
            b'a'..=b'z' | b'A'..=b'Z' | b'(' | 0x80..=0xFF if config.fancy_lists => {
                self.start_list_item(container)
            }
            _ => Start::None,
        }
    }
}

#[derive(PartialEq, Eq)]
enum LineStart {
    Read,
    Skipped,
}
