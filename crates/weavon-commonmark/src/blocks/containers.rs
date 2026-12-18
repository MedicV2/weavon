use std::borrow::Cow;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

use weavon_ast::{Attr, Text};

use super::leaves::parse_reference;
use super::{Content, Continue, Kind, Parser, Start, alert_title};
use crate::attrs;
use crate::scan::is_space_or_tab;

impl Parser<'_> {
    pub(super) fn continue_block(&mut self, container: usize) -> Continue {
        enum Cont {
            Matched,
            NotMatched,
            BlockQuote,
            Item(super::ListData),
            FootnoteDef,
            Div,
            Definition(usize),
            FencedCode(u8, usize, usize),
            IndentedCode,
            HtmlBlock(u8),
            Paragraph,
            Table(usize),
        }
        let cont = match self.kind(container) {
            Kind::Document | Kind::List(_) | Kind::DefList | Kind::DefItem { .. } => Cont::Matched,
            Kind::Heading { .. } | Kind::ThematicBreak => Cont::NotMatched,
            Kind::BlockQuote => Cont::BlockQuote,
            Kind::Item(data) => Cont::Item(*data),
            Kind::FootnoteDef(_) => Cont::FootnoteDef,
            Kind::Div { .. } => Cont::Div,
            Kind::Definition { indent } => Cont::Definition(*indent),
            Kind::CodeBlock(ci) if self.code_blocks.at(*ci).fenced => {
                let code = &self.code_blocks[*ci];
                Cont::FencedCode(code.fence_char, code.fence_len, code.fence_offset)
            }
            Kind::CodeBlock(_) => Cont::IndentedCode,
            Kind::HtmlBlock(t) => Cont::HtmlBlock(*t),
            Kind::Paragraph => Cont::Paragraph,
            Kind::Table(table) => Cont::Table(*table),
        };
        match cont {
            Cont::Matched => Continue::Matched,
            Cont::NotMatched => Continue::NotMatched,
            Cont::BlockQuote => {
                if !self.indented && self.byte(self.next_nonspace) == b'>' {
                    self.advance_next_nonspace();
                    self.advance_offset(1, false);
                    if is_space_or_tab(self.byte(self.offset)) {
                        self.advance_offset(1, true);
                    }
                    Continue::Matched
                } else {
                    Continue::NotMatched
                }
            }
            Cont::Item(data) => {
                // After a blank line, an item with no closed child continues only on a blank
                // line (`listItemSpec`). The open last child is on the node stack upstream, not a
                // child yet. A block of attribute lines is a child of the item upstream.
                let (blanks, closed) = self.nodes.get(container).map_or((false, 0), |n| {
                    let open_last = n.children.last().is_some_and(|&c| self.is_open(c));
                    (
                        !n.blanks_slice().is_empty(),
                        n.children.len() + n.removed_children - usize::from(open_last),
                    )
                });
                let no_children =
                    closed == 0 && self.attr_block.is_none_or(|(block, _)| block != container);
                if blanks && no_children && !self.blank {
                    return Continue::NotMatched;
                }
                let needed = data.marker_offset as usize + data.padding as usize;
                if self.blank {
                    self.advance_next_nonspace();
                } else if self.indent >= needed {
                    self.advance_offset(needed, true);
                } else {
                    return Continue::NotMatched;
                }
                Continue::Matched
            }
            Cont::FootnoteDef => {
                if self.blank {
                    self.advance_next_nonspace();
                } else if self.indent >= 4 {
                    self.advance_offset(4, true);
                } else {
                    return Continue::NotMatched;
                }
                Continue::Matched
            }
            Cont::Div => {
                if self.div_close_target() == Some(container) {
                    self.record_line(container, self.next_nonspace);
                    let parent = self.parent(container);
                    while self.tip != parent {
                        let tip = self.tip;
                        self.finalize(tip);
                        if tip == container {
                            break;
                        }
                    }
                    self.add_empty_paragraph();
                    return Continue::LineDone;
                }
                Continue::Matched
            }
            Cont::Definition(indent) => {
                if self.indent >= indent {
                    self.advance_offset(indent, true);
                } else if self.blank {
                    self.advance_next_nonspace();
                } else {
                    return Continue::NotMatched;
                }
                Continue::Matched
            }
            Cont::FencedCode(fence_char, fence_len, fence_offset) => {
                let rest = self.rest().as_bytes();
                let run = rest.iter().take_while(|&&b| b == fence_char).count();
                let after = rest.get(run..).unwrap_or(&[]);
                if self.indent <= 3
                    && run >= fence_len
                    && run >= 3
                    && after.iter().all(|&b| is_space_or_tab(b))
                {
                    self.record_line(container, self.next_nonspace);
                    self.finalize(container);
                    self.add_empty_paragraph();
                    return Continue::LineDone;
                }
                let mut i = fence_offset;
                while i > 0 && is_space_or_tab(self.byte(self.offset)) {
                    self.advance_offset(1, true);
                    i -= 1;
                }
                Continue::Matched
            }
            Cont::IndentedCode => {
                if self.indent >= 4 {
                    self.advance_offset(4, true);
                    Continue::Matched
                } else if self.blank {
                    self.advance_next_nonspace();
                    Continue::Matched
                } else {
                    Continue::NotMatched
                }
            }
            Cont::HtmlBlock(t) => {
                if self.blank && (t == 6 || t == 7) {
                    Continue::NotMatched
                } else {
                    Continue::Matched
                }
            }
            Cont::Paragraph => {
                if self.blank {
                    Continue::NotMatched
                } else {
                    Continue::Matched
                }
            }
            Cont::Table(table) => {
                let full = self.tables.get(table).is_some_and(|data| {
                    data.rows.len() * data.aligns.len() - data.cells > self.config.max_added_cells
                });
                if self.blank || full {
                    Continue::NotMatched
                } else if let Some(row) = self.table_row() {
                    self.pending_table_row = Some(row);
                    Continue::Matched
                } else {
                    Continue::NotMatched
                }
            }
        }
    }

    /// Returns the open div that the closing fence of this line closes: the
    /// innermost open div with a fence that is not longer than the line's fence.
    pub(super) fn div_close_target(&mut self) -> Option<usize> {
        if let Some((line, offset, target)) = self.div_close
            && line == self.line_number
            && offset == self.offset
        {
            return target;
        }
        let rest = self.rest();
        let colons = rest.bytes().take_while(|&b| b == b':').count();
        let closing = !self.indented
            && colons >= 3
            && rest
                .get(colons..)
                .is_some_and(|r| r.bytes().all(is_space_or_tab));
        let mut target = None;
        if closing {
            let mut cursor = self.open_divs.len().checked_sub(1);
            while let Some(index) = cursor {
                crate::steps::add(1);
                let Some(&(node, fence, shorter)) = self.open_divs.get(index) else {
                    break;
                };
                if fence <= colons {
                    target = Some(node);
                    break;
                }
                cursor = shorter;
            }
        }
        self.div_close = Some((self.line_number, self.offset, target));
        target
    }

    /// Returns the deepest open div that a chain of nested open divs reaches from `top`.
    pub(super) fn div_chain_end(&mut self, top: usize) -> usize {
        let mut end = self.div_chain_end.get(&top).copied().unwrap_or(top);
        while end != top && !self.is_open(end) {
            crate::steps::add(1);
            end = self.parent(end);
        }
        while let Some(child) = self.last_child(end) {
            crate::steps::add(1);
            if self.is_open(child) && matches!(self.kind(child), Kind::Div { .. }) {
                end = child;
            } else {
                break;
            }
        }
        self.div_chain_end.insert(top, end);
        end
    }

    pub(super) fn start_attributes(&mut self, container: usize) -> Start {
        if self.indented
            || self.byte(self.next_nonspace) != b'{'
            || matches!(self.kind(container), Kind::Paragraph)
        {
            return Start::None;
        }
        let rest = self.rest();
        let pairs = match attrs::parse_attributes(rest, 0) {
            Some((end, pairs))
                if rest
                    .get(end..)
                    .is_some_and(|r| r.bytes().all(is_space_or_tab)) =>
            {
                pairs
            }
            _ => match self.multiline_attributes(self.next_nonspace) {
                Some((pairs, lines)) => {
                    self.skip_lines = lines;
                    pairs
                }
                None => return Start::None,
            },
        };
        self.close_unmatched_blocks();
        // An attribute line is a leaf block: close open containers that cannot
        // hold leaf blocks (such as a list or definition list) so their blank
        // lines finalize at this line instead of at EOF (I-CM-18).
        while !self.can_contain(self.tip, &Kind::Paragraph) {
            let tip = self.tip;
            self.finalize(tip);
        }
        let container = self.tip;
        // Attribute lines that follow each other are one block. A new block replaces the
        // attributes that wait (`attributeSpec` and `addNodeToStack` in `Commonmark/Blocks.hs`).
        let follows = self
            .attr_block
            .is_some_and(|(block, last)| block == container && last + 1 == self.line_number);
        match &mut self.pending_attrs {
            Some(waiting) if follows => waiting.extend(pairs),
            waiting => *waiting = Some(pairs),
        }
        self.attr_block = Some((container, self.line_number + self.skip_lines));
        Start::Consumed
    }

    fn push_open_div(&mut self, node: usize, fence: usize) {
        let mut shorter = self.open_divs.len().checked_sub(1);
        while let Some(index) = shorter {
            crate::steps::add(1);
            match self.open_divs.get(index) {
                Some(&(_, other, below)) if other >= fence => shorter = below,
                _ => break,
            }
        }
        self.open_divs.push((node, fence, shorter));
    }

    /// Reads an attribute group that starts at `offset` of this line and ends on
    /// a later line, with only white space after it on that line, as the
    /// `commonmark` parser reads the raw input. Returns the attributes and the
    /// number of later lines that the group holds.
    fn multiline_attributes(&self, offset: usize) -> Option<(attrs::Pairs, usize)> {
        let index = self.line_number.checked_sub(1)?;
        let start = self.line_starts.get(index)? + offset;
        let (end, pairs) = attrs::parse_attributes(self.full, start)?;
        let line_end = self
            .full
            .get(end..)?
            .find('\n')
            .map_or(self.full.len(), |i| end + i);
        if !self.full.get(end..line_end)?.bytes().all(is_space_or_tab) {
            return None;
        }
        let last = self
            .line_starts
            .partition_point(|&s| s <= end)
            .checked_sub(1)?;
        let lines = last.checked_sub(index)?;
        (lines > 0).then_some((pairs, lines))
    }

    /// Returns `true` when an attribute group starts at `offset` of this line and ends on a later line.
    fn attribute_group_ends(&self, offset: usize) -> bool {
        let Some(start) = self
            .line_number
            .checked_sub(1)
            .and_then(|index| self.line_starts.get(index))
            .map(|s| s + offset)
        else {
            return false;
        };
        let line_end = self
            .full
            .get(start..)
            .and_then(|r| r.find('\n'))
            .map(|i| start + i);
        attrs::parse_attributes(self.full, start)
            .is_some_and(|(end, _)| line_end.is_some_and(|line_end| end > line_end))
    }

    pub(super) fn start_block_quote(&mut self) -> Start {
        if self.indented || self.byte(self.next_nonspace) != b'>' || !self.depth_ok() {
            return Start::None;
        }
        self.advance_next_nonspace();
        self.advance_offset(1, false);
        if is_space_or_tab(self.byte(self.offset)) {
            self.advance_offset(1, true);
        }
        self.close_unmatched_blocks();
        let index = self.add_child(Kind::BlockQuote);
        if self.config.alerts
            && self
                .nodes
                .get(index)
                .is_some_and(|n| n.start_line == self.line_number)
        {
            let rest = self
                .line
                .get(self.offset..)
                .unwrap_or("")
                .trim_end_matches([' ', '\t']);
            if let Some(name) = rest.strip_prefix("[!").and_then(|r| r.strip_suffix(']'))
                && alert_title(name).is_some()
            {
                if let Some(node) = self.nodes.get_mut(index) {
                    node.content = Content::Owned(Text::from(name.to_uppercase()));
                }
                self.add_empty_paragraph();
                return Start::Consumed;
            }
        }
        Start::Container
    }

    pub(super) fn start_div(&mut self) -> Start {
        if self.indented || !self.depth_ok() {
            return Start::None;
        }
        let rest = self.rest();
        let fence_len = rest.bytes().take_while(|&b| b == b':').count();
        if fence_len < 3 {
            return Start::None;
        }
        let after = rest.get(fence_len..).unwrap_or("");
        let spec = after.trim_matches([' ', '\t']);
        if spec.is_empty() {
            return Start::None;
        }
        let spec_offset = self.next_nonspace
            + fence_len
            + (after.len() - after.trim_start_matches([' ', '\t']).len());
        let attr = match attrs::parse_attributes(spec, 0) {
            Some((end, pairs)) if spec.get(end..).is_some_and(|r| r.trim().is_empty()) => {
                attrs::merge(pairs, Attr::default())
            }
            _ if spec.starts_with('{') && self.multiline_attributes(spec_offset).is_some() => {
                let (pairs, lines) = self.multiline_attributes(spec_offset).unwrap_or_default();
                self.skip_lines = lines;
                attrs::merge(pairs, Attr::default())
            }
            // A complete group with text after it on its last line is no div start.
            _ if spec.starts_with('{') && self.attribute_group_ends(spec_offset) => {
                return Start::None;
            }
            _ => {
                if spec.contains([' ', '\t']) {
                    return Start::None;
                }
                Attr::new("", vec![text_from(spec)], Vec::new())
            }
        };
        self.close_unmatched_blocks();
        let index = self.add_child(Kind::Div { fence_len });
        self.push_open_div(index, fence_len);
        if let Some(node) = self.nodes.get_mut(index) {
            node.set_attr(attr);
        }
        self.offset = self.line.len();
        Start::Container
    }

    /// Removes link reference definitions from the start of the text of the paragraph
    /// `index`. With `rebase_relative_paths`, a target gets the folder of the file
    /// that holds the definition.
    pub(super) fn extract_refs(&mut self, index: usize, content: &str) -> String {
        let len = self.ref_definitions_len(index, content);
        content.get(len..).unwrap_or("").to_owned()
    }

    /// Reads the link reference definitions at the start of the text of the
    /// paragraph `index`, as `extract_refs` does, and returns their length in bytes.
    fn ref_definitions_len(&mut self, index: usize, content: &str) -> usize {
        if !content.starts_with('[') {
            return 0;
        }
        let line = self.nodes.get(index).map_or(1, |n| n.start_line);
        let dir = self.config.source_dir(line);
        let mut rest = content;
        while rest.starts_with('[') {
            crate::steps::add(1);
            match parse_reference(rest, self.config.attributes) {
                Some((len, label, mut def)) => {
                    if dir.is_some() {
                        let rebased =
                            crate::rebase::rebase_path_cow(dir, Cow::Borrowed(def.url.as_str()));
                        if let Cow::Owned(s) = rebased {
                            def.url = Text::from(s);
                        }
                    }
                    self.refs.entry(label).or_insert(def);
                    rest = rest.get(len..).unwrap_or("");
                }
                None => break,
            }
        }
        content.len() - rest.len()
    }

    pub(super) fn finalize(&mut self, index: usize) {
        let parent = self.parent(index);
        let (mut line, mut blank) = self
            .nodes
            .get(index)
            .map_or((0, false), |n| (n.blank_line, n.last_line_blank));
        // The newest value comes from the last child, because later lines go to later children.
        // Reading only that child keeps a block that opens again (a definition list) at constant cost.
        let last = self
            .nodes
            .get(index)
            .and_then(|n| n.children.last().copied());
        if let Some(child) = last.and_then(|c| self.nodes.get(c))
            && child.blank_line > line
        {
            line = child.blank_line;
            blank = child.last_line_blank;
        }
        if let Some(node) = self.nodes.get_mut(index) {
            node.blank_line = line;
            node.last_line_blank = blank;
        }
        if let Some(node) = self.nodes.get_mut(index) {
            node.open = false;
        }
        enum Fin {
            Other,
            Div,
            DefList,
            Paragraph,
            IndentedCode,
            Item,
            List(super::ListData),
            FootnoteDef,
        }
        let fin = match self.kind(index) {
            Kind::Div { .. } => Fin::Div,
            Kind::DefList => Fin::DefList,
            Kind::Paragraph => Fin::Paragraph,
            Kind::CodeBlock(ci) if !self.code_blocks.at(*ci).fenced => Fin::IndentedCode,
            Kind::Item(_) => Fin::Item,
            Kind::List(data) => Fin::List(*data),
            Kind::FootnoteDef(_) => Fin::FootnoteDef,
            _ => Fin::Other,
        };
        if matches!(fin, Fin::Div)
            && let Some(position) = self
                .open_divs
                .iter()
                .rposition(|(node, _, _)| *node == index)
        {
            let above: Vec<(usize, usize)> = self
                .open_divs
                .drain(position..)
                .skip(1)
                .map(|(node, fence, _)| (node, fence))
                .collect();
            for (node, fence) in above {
                self.push_open_div(node, fence);
            }
        }
        if self.config.positions
            && matches!(fin, Fin::Div | Fin::DefList)
            && let Some(node) = self.nodes.get_mut(index)
            && let Some(source) = node.source.as_deref_mut()
        {
            let closing_line = self
                .div_close
                .is_some_and(|(line, _, target)| line == self.line_number && target == Some(index));
            source.finish_at(
                self.line_number
                    + self.config.line_offset
                    + usize::from(closing_line || self.at_end),
            );
        }
        match fin {
            Fin::Paragraph => {
                let mut content = self
                    .nodes
                    .get_mut(index)
                    .map(|n| std::mem::take(&mut n.content))
                    .unwrap_or_default();
                let refs_len = self.ref_definitions_len(index, content.as_str(self.full));
                if refs_len > 0 {
                    content.advance_start(refs_len);
                } else if let Content::Owned(ref text) = content
                    && text.capacity() > text.len().saturating_mul(2).saturating_add(256)
                {
                    content = Content::Owned(text_from(text));
                }
                let empty = content
                    .as_str(self.full)
                    .trim_matches([' ', '\t', '\n'])
                    .is_empty()
                    && !self.nodes.get(index).is_some_and(|n| n.keep);
                if let Some(node) = self.nodes.get_mut(index) {
                    node.content_origin += refs_len;
                    node.content = content;
                }
                if empty
                    && let Some(p) = self.nodes.get_mut(parent)
                    && p.children.last() == Some(&index)
                {
                    p.children.pop();
                    p.removed_children += 1;
                }
            }
            Fin::IndentedCode => {
                if let Some(node) = self.nodes.get_mut(index) {
                    let content = std::mem::take(&mut node.content);
                    let raw = content.as_str(self.full);
                    let mut lines: Vec<&str> = raw.split_terminator('\n').collect();
                    while lines.last().is_some_and(|l| l.bytes().all(|b| b == b' ')) {
                        lines.pop();
                    }
                    if self.config.positions
                        && let Some(source) = node.source.as_deref_mut()
                    {
                        source.finish_at(node.start_line + self.config.line_offset + lines.len());
                    }
                    let mut text = lines.join("\n");
                    text.push('\n');
                    node.content = Content::Owned(Text::from(text));
                }
            }
            Fin::Item => self.finalize_item_blanks(index),
            Fin::List(mut data) => {
                data.tight = self.finalize_list_blanks(index);
                if let Some(node) = self.nodes.get_mut(index) {
                    node.kind = Kind::List(data);
                }
            }
            Fin::FootnoteDef => {
                if let Some(node) = self.nodes.get_mut(parent)
                    && node.children.last() == Some(&index)
                {
                    node.children.pop();
                }
                self.notes.push(index);
            }
            Fin::Other | Fin::Div | Fin::DefList => {}
        }
        self.tip = parent;
    }

    /// The line of the parser position at a finalization: the end of the input is one line
    /// after the last line, as `sourceLine` of the end position in `Commonmark/Blocks.hs`.
    pub(super) fn current_line(&self) -> usize {
        self.line_number + usize::from(self.at_end)
    }
}
