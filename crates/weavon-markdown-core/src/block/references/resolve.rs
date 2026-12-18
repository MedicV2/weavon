use super::*;
use weavon_core::shared::text_from;

impl Parser {
    pub fn resolve_document(&mut self, blocks: &mut Vec<Block>, top_resolve: &[usize]) {
        if self.strip_comments || self.deadline.is_some() || self.cancel.is_some() {
            self.resolve_blocks_in_place(blocks);
        } else if self.depth < self.max_depth {
            self.depth += 1;
            for &idx in top_resolve {
                if !self.can_read() {
                    blocks.truncate(idx);
                    break;
                }
                if let Some(block) = blocks.get_mut(idx) {
                    self.resolve_block_in_place(block);
                }
            }
            self.depth -= 1;
        }
        if self.note_pos.is_empty() && self.log.is_empty() {
            return;
        }
        let mut unused: Vec<(Text, SourcePos)> = Vec::new();
        let mut used = crate::inline::FastHashSet::default();
        used.reserve(self.used_notes.len());
        for s in &self.used_notes {
            used.insert(s.as_ref());
        }
        let mut seen = crate::inline::FastHashSet::default();
        for (key, pos) in self.note_pos.iter().rev() {
            if !used.contains(key.as_ref()) && seen.insert(key.as_ref()) {
                unused.push((text_from(key.as_ref()), pos.clone()));
            }
        }
        if unused.is_empty() && self.log.is_empty() {
            return;
        }
        unused.reverse();
        let mut messages: Vec<LogMessage> = unused
            .into_iter()
            .map(|(key, pos)| LogMessage::NoteDefinedButNotUsed(key, pos))
            .collect();
        let mut others: Vec<LogMessage> = Vec::new();
        for message in self.log.drain(..) {
            if let LogMessage::DuplicateNoteReference(..) = message {
                messages.push(message);
            } else {
                others.push(message);
            }
        }
        others.extend(messages);
        self.log = others;
    }

    pub fn resolve_blocks(&mut self, mut blocks: Vec<Block>) -> Vec<Block> {
        self.resolve_blocks_in_place(&mut blocks);
        blocks
    }

    pub fn resolve_blocks_in_place(&mut self, blocks: &mut Vec<Block>) {
        if self.depth >= self.max_depth {
            return;
        }
        self.depth += 1;
        let strip = self.strip_comments;
        if strip {
            let mut write = 0;
            for read in 0..blocks.len() {
                if !self.can_read() {
                    break;
                }
                if !crate::inline::is_comment_block(&blocks[read]) {
                    if write != read {
                        blocks.swap(write, read);
                    }
                    self.resolve_block_in_place(blocks.at_mut(write));
                    write += 1;
                }
            }
            blocks.truncate(write);
        } else {
            let mut processed = 0;
            for block in blocks.iter_mut() {
                if !self.can_read() {
                    break;
                }
                self.resolve_block_in_place(block);
                processed += 1;
            }
            blocks.truncate(processed);
        }
        self.depth -= 1;
    }

    fn implicit_figure(&self, xs: &[Inline]) -> Option<Block> {
        let [Inline::Image(b)] = xs else {
            return None;
        };
        let (attr, alt, target) = &**b;
        if !self.ext(Extension::ImplicitFigures) || alt.is_empty() {
            return None;
        }
        // An Obsidian embed stays an inline image: its alias is no caption.
        if self.ext(Extension::XEmbeds) && attr.has_class("obsidian-embed") {
            return None;
        }
        let mut image_attr = attr.clone();
        let id = std::mem::take(&mut image_attr.id);
        // The first `alt` value is the image description and the first
        // `latex-placement` value moves to the figure. Each copy of the two
        // keys leaves the image.
        let first = |key: &str| {
            image_attr
                .attributes
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        };
        let description = first("alt").map_or_else(|| alt.clone(), |text| words(&text));
        let placement = first("latex-placement").map(|v| ("latex-placement".into(), v));
        image_attr
            .attributes
            .retain(|(k, _)| k != "alt" && k != "latex-placement");
        Some(Block::figure(
            Attr::new(id, vec![], placement.into_iter().collect()),
            Caption {
                short: None,
                long: vec![Block::Plain(alt.clone())],
            },
            vec![Block::Plain(vec![Inline::image(
                image_attr,
                description,
                target.clone(),
            )])],
        ))
    }

    fn resolve_block_in_place(&mut self, block: &mut Block) {
        match block {
            Block::RawBlock(b) if b.0.as_str() == "tex" => {
                let (_, raw) = &mut **b;
                if self.ext(Extension::LatexMacros) {
                    crate::step(raw.len());
                    *raw = (self.cold.expand_raw_block)(self, raw);
                }
            }
            // An image alone in a paragraph is a figure, also when the
            // paragraph is plain, as in a tight list item.
            Block::Para(xs) => {
                if !self.strip_comments && !matches!(xs.last(), Some(Inline::RawInline(..))) {
                    if xs.len() == 1
                        && let Some(fig) = self.implicit_figure(xs)
                    {
                        *block = fig;
                    }
                    return;
                }
                let resolved = self.resolve_inlines(std::mem::take(xs));
                if let Some(fig) = self.implicit_figure(&resolved) {
                    *block = fig;
                } else {
                    *xs = resolved;
                }
            }
            Block::Plain(xs) => {
                if !self.strip_comments && !matches!(xs.last(), Some(Inline::RawInline(..))) {
                    if !self.inline_cells
                        && xs.len() == 1
                        && let Some(fig) = self.implicit_figure(xs)
                    {
                        *block = fig;
                    }
                    return;
                }
                let resolved = self.resolve_inlines(std::mem::take(xs));
                if !self.inline_cells
                    && let Some(fig) = self.implicit_figure(&resolved)
                {
                    *block = fig;
                } else {
                    *xs = resolved;
                }
            }
            Block::Header(b) => {
                let (level, attr, xs) = &mut **b;
                if !self.strip_comments && !matches!(xs.last(), Some(Inline::RawInline(..))) {
                    if *level < 0 {
                        self.finish_header(level, attr, xs);
                    }
                    return;
                }
                let resolved = self.resolve_inlines(std::mem::take(xs));
                if *level < 0 {
                    self.finish_header(level, attr, &resolved);
                }
                *xs = resolved;
            }
            Block::LineBlock(lines) => {
                for line in lines.iter_mut() {
                    if !self.strip_comments && !matches!(line.last(), Some(Inline::RawInline(..))) {
                        continue;
                    }
                    *line = self.resolve_inlines(std::mem::take(line));
                }
            }
            Block::BlockQuote(xs) => {
                self.resolve_blocks_in_place(xs);
            }
            Block::Div(b) => {
                let (_, xs) = &mut **b;
                self.resolve_blocks_in_place(xs);
            }
            Block::BulletList(items) => {
                for item in items.iter_mut() {
                    self.resolve_blocks_in_place(item);
                }
            }
            Block::OrderedList(b) => {
                let (_, items) = &mut **b;
                for item in items.iter_mut() {
                    self.resolve_blocks_in_place(item);
                }
            }
            Block::DefinitionList(items) => {
                for (term, defs) in items.iter_mut() {
                    if self.strip_comments || matches!(term.last(), Some(Inline::RawInline(..))) {
                        *term = self.resolve_inlines(std::mem::take(term));
                    }
                    for def in defs.iter_mut() {
                        self.resolve_blocks_in_place(def);
                    }
                }
            }
            Block::Table(table) => {
                self.resolve_blocks_in_place(&mut table.caption.long);
                let attributes = &mut table.attr.attributes;
                let grid = attributes.iter().any(|(k, _)| k.as_str() == GRID_MARK);
                if grid {
                    attributes.retain(|(k, _)| k.as_str() != GRID_MARK);
                }
                let saved = std::mem::replace(&mut self.inline_cells, !grid);
                for row in table
                    .head
                    .rows
                    .iter_mut()
                    .chain(
                        table
                            .bodies
                            .iter_mut()
                            .flat_map(|b| b.head.iter_mut().chain(b.body.iter_mut())),
                    )
                    .chain(table.foot.rows.iter_mut())
                {
                    for cell in &mut row.cells {
                        self.resolve_blocks_in_place(&mut cell.content);
                    }
                }
                self.inline_cells = saved;
            }
            // A figure comes from a paragraph that is resolved already, for
            // example in a metadata value that is resolved a second time.
            _ => {}
        }
    }

    fn resolve_placeholder(&mut self, idx: usize) -> Vec<Inline> {
        let Some(pending) = self.pending_inlines.get(idx).cloned() else {
            return Vec::new();
        };
        let previous_line = self.source_line;
        self.source_line = pending.source_line;
        let previous_dir = match pending.directory {
            Some(dir) => Some(std::mem::replace(&mut self.inline_directory, dir)),
            None if !self.inline_directory.is_empty() => {
                Some(std::mem::take(&mut self.inline_directory))
            }
            None => None,
        };
        let prev_no_nl =
            std::mem::replace(&mut self.no_trailing_newline, pending.no_trailing_newline);
        let prev_sp_brk =
            std::mem::replace(&mut self.trailing_space_break, pending.trailing_space_break);
        let text = pending.text.as_str();
        let parsed = if pending.skip_plain {
            self.parse_inlines_skip_plain(text)
        } else {
            self.parse_inlines(text)
        };
        self.trailing_space_break = prev_sp_brk;
        self.no_trailing_newline = prev_no_nl;
        if let Some(prev) = previous_dir {
            self.inline_directory = prev;
        }
        self.source_line = previous_line;
        parsed
    }

    pub fn resolve_inlines(&mut self, inlines: Vec<Inline>) -> Vec<Inline> {
        // Fast path: single placeholder (the common case for almost every deferred block).
        if inlines.len() == 1
            && let Some(Inline::RawInline(b)) = inlines.first()
            && let Some(idx) = placeholder_index(&b.0, &b.1)
        {
            let parsed = self.resolve_placeholder(idx);
            if !self.strip_comments {
                return parsed;
            }
            let out = (self.cold.strip_comments)(parsed);
            return if self.inline_cells {
                out
            } else {
                crate::inline::normalize(out)
            };
        }
        // Fast path: already resolved inlines with no raw elements.
        if !self.strip_comments && !inlines.iter().any(|x| matches!(x, Inline::RawInline(..))) {
            return inlines;
        }
        let mut out = Vec::new();
        for inline in inlines {
            match inline {
                Inline::RawInline(b) if placeholder_index(&b.0, &b.1).is_some() => {
                    let Some(idx) = placeholder_index(&b.0, &b.1) else {
                        continue;
                    };
                    let parsed = self.resolve_placeholder(idx);
                    // The first text takes the list of its inlines, which
                    // has the exact size, as it is.
                    if out.is_empty() {
                        out = parsed;
                    } else {
                        out.extend(parsed);
                    }
                }
                // A raw TeX block of the metadata is a raw inline here. Its
                // macro definitions apply to the body (oracle: 4667).
                Inline::RawInline(b) if b.0.as_str() == "tex" => {
                    let (format, text) = *b;
                    (self.cold.define_macros)(self, &text);
                    out.push(Inline::raw_inline(format, text));
                }
                other => out.push(other),
            }
        }
        let out = crate::inline::normalize(out);
        if !self.strip_comments {
            return out;
        }
        // Oracle: a paragraph loses the white space at its ends after the
        // comments go away. A cell of a pipe table keeps it.
        let out = (self.cold.strip_comments)(out);
        if self.inline_cells {
            out
        } else {
            crate::inline::normalize(out)
        }
    }

    pub fn resolve_meta(&mut self, mut value: MetaValue) -> MetaValue {
        self.resolve_meta_in_place(&mut value);
        value
    }

    pub(in crate::block) fn resolve_meta_in_place(&mut self, value: &mut MetaValue) {
        match value {
            MetaValue::MetaInlines(xs) => *xs = self.resolve_inlines(std::mem::take(xs)),
            MetaValue::MetaBlocks(xs) => *xs = self.resolve_blocks(std::mem::take(xs)),
            MetaValue::MetaList(xs) => {
                for item in xs {
                    self.resolve_meta_in_place(item);
                }
            }
            MetaValue::MetaMap(map) => {
                for item in map.values_mut() {
                    self.resolve_meta_in_place(item);
                }
            }
            MetaValue::MetaString(_) | MetaValue::MetaBool(_) => {}
        }
    }
}
