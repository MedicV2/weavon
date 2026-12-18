use super::*;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

struct DocxIdSet {
    used: HashSet<Text>,
    next_suffix: HashMap<Text, usize>,
}

impl DocxIdSet {
    fn with_capacity(cap: usize) -> Self {
        Self {
            used: HashSet::with_capacity(cap),
            next_suffix: HashMap::new(),
        }
    }

    fn unique(&mut self, base: &str) -> Text {
        let base = if base.is_empty() { "section" } else { base };
        let key = text_from(base);
        if self.used.insert(key.clone()) {
            return key;
        }
        let next = match self.next_suffix.get_mut(base) {
            Some(next) => next,
            None => self.next_suffix.entry(key).or_insert(1),
        };
        let mut candidate = Text::with_capacity(base.len() + 12);
        let mut digits = [0u8; 20];
        loop {
            candidate.clear();
            candidate.push_str(base);
            candidate.push('-');
            let mut n = *next;
            *next += 1;
            let mut pos = digits.len();
            loop {
                pos -= 1;
                *digits.at_mut(pos) = b'0' + (n % 10) as u8;
                n /= 10;
                if n == 0 {
                    break;
                }
            }
            if let Ok(s) = std::str::from_utf8(digits.at(pos..)) {
                candidate.push_str(s);
            }
            if self.used.insert(candidate.clone()) {
                return candidate;
            }
        }
    }
}

pub(in crate::convert) fn apply_identifiers_and_bookmarks(
    blocks: &mut [Block],
    options: &ReaderOptions,
    facts: &BodyFacts,
    meta_blocks: usize,
    native: bool,
) {
    let anchor_count = facts.anchor_count;
    let has_hash_links = facts.has_hash_links;
    let has_anchors = anchor_count > 0;
    let est_headings = if !facts.has_nested_headings {
        blocks
            .iter()
            .filter(|b| matches!(b, Block::Header(_)))
            .count()
    } else {
        16
    };
    let mut ids = HeadingIds {
        options,
        // Pandoc's DOCX reader always assigns heading identifiers (oracle-verified:
        // even with `docx-auto_identifiers`, headings receive auto-generated IDs).
        auto_ids: true,
        has_anchors: has_anchors && !native,
        record_retarget: has_hash_links && !native,
        heading_bookmarks: &facts.heading_bookmarks,
        meta_blocks,
        bookmark_cursor: 0,
        id_set: DocxIdSet::with_capacity(est_headings),
        retarget: HashMap::new(),
        scratch: Text::default(),
        stripped: 0,
    };
    ids.assign(blocks, facts.has_nested_headings);
    let stripped_anchors = ids.stripped;
    let mut retarget = ids.retarget;

    if native {
        if has_anchors {
            drop_heading_anchors(blocks, &mut retarget);
        }
        return;
    }

    if !has_anchors || stripped_anchors == anchor_count {
        if has_hash_links && !retarget.is_empty() {
            retarget_links(blocks, &retarget);
        }
        return;
    }

    // One walk collapses the anchors and collects the link fragments. A
    // retargeted link refers to the end of its retarget chain.
    let (fragments, remaining_anchors, collapsed_any) =
        collapse_adjacent_anchors(blocks, &mut retarget, has_hash_links);
    let referenced = if retarget.is_empty() || fragments.is_empty() {
        fragments
    } else {
        retarget_links(blocks, &retarget);
        fragments
            .iter()
            .map(|frag| text_from(retarget_chain_end(&retarget, frag)))
            .collect()
    };
    let pruned_any = if remaining_anchors > 0 {
        prune_unreferenced_anchors(blocks, &referenced)
    } else {
        false
    };
    if collapsed_any || pruned_any {
        // Only <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> mode prunes anchors, and Pandoc keeps heading edges.
        trim_all_block_edges(blocks, true);
    }
}

struct HeadingIds<'o> {
    options: &'o ReaderOptions,
    auto_ids: bool,
    has_anchors: bool,
    record_retarget: bool,
    heading_bookmarks: &'o [(usize, Text)],
    meta_blocks: usize,
    bookmark_cursor: usize,
    id_set: DocxIdSet,
    retarget: HashMap<Text, Text>,
    scratch: Text,
    stripped: usize,
}

impl HeadingIds<'_> {
    fn assign(&mut self, blocks: &mut [Block], has_nested_headings: bool) {
        if !has_nested_headings {
            if !self.has_anchors && self.auto_ids {
                for (idx, block) in blocks.iter_mut().enumerate() {
                    if let Block::Header(b) = block {
                        let (_, attr, inlines) = &mut **b;
                        if attr.id.is_empty() {
                            let extensions = self.options.extensions;
                            if try_fast_ascii_identifier(inlines, extensions, &mut self.scratch) {
                                attr.id = self.id_set.unique(&self.scratch);
                            } else {
                                let base = auto_identifier(inlines, extensions);
                                attr.id = self.id_set.unique(&base);
                            }
                        }
                        if !self.heading_bookmarks.is_empty() {
                            self.register_deferred(idx, block);
                        }
                    }
                }
                return;
            }
            for (idx, block) in blocks.iter_mut().enumerate() {
                if matches!(block, Block::Header(_)) {
                    self.block(block, false);
                    if !self.heading_bookmarks.is_empty() {
                        self.register_deferred(idx, block);
                    }
                }
            }
            return;
        }
        for (idx, block) in blocks.iter_mut().enumerate() {
            self.block(block, true);
            if !self.heading_bookmarks.is_empty() {
                self.register_deferred(idx, block);
            }
        }
    }

    fn register_deferred(&mut self, idx: usize, block: &Block) {
        let raw_idx = idx + self.meta_blocks;
        let bookmarks = self.heading_bookmarks;
        while self.bookmark_cursor < bookmarks.len() && bookmarks[self.bookmark_cursor].0 < raw_idx
        {
            self.bookmark_cursor += 1;
        }
        while self.bookmark_cursor < bookmarks.len() && bookmarks[self.bookmark_cursor].0 == raw_idx
        {
            if self.record_retarget
                && let Block::Header(b) = block
                && !b.1.id.is_empty()
                && bookmarks[self.bookmark_cursor].1 != b.1.id
            {
                self.retarget
                    .insert(bookmarks[self.bookmark_cursor].1.clone(), b.1.id.clone());
            }
            self.bookmark_cursor += 1;
        }
    }

    fn blocks(&mut self, blocks: &mut [Block], walk_inlines: bool) {
        for b in blocks {
            self.block(b, walk_inlines);
        }
    }

    fn block(&mut self, block: &mut Block, walk_inlines: bool) {
        match block {
            Block::Header(b) => {
                let (_, attr, inlines) = &mut **b;
                self.header(attr, inlines, walk_inlines);
            }
            Block::Para(inls) | Block::Plain(inls) => {
                if walk_inlines {
                    self.inlines(inls);
                }
            }
            Block::LineBlock(lines) => {
                if walk_inlines {
                    for line in lines {
                        self.inlines(line);
                    }
                }
            }
            Block::BlockQuote(bs) => self.blocks(bs, walk_inlines),
            Block::Div(bx) => {
                let (_, bs) = &mut **bx;
                self.blocks(bs, walk_inlines);
            }
            Block::Figure(bx) => {
                let (_, cap, bs) = &mut **bx;
                if walk_inlines && let Some(short) = &mut cap.short {
                    self.inlines(short);
                }
                self.blocks(&mut cap.long, walk_inlines);
                self.blocks(bs, walk_inlines);
            }
            Block::BulletList(items) => {
                for item in items {
                    self.blocks(item, walk_inlines);
                }
            }
            Block::OrderedList(bx) => {
                let (_, items) = &mut **bx;
                for item in items {
                    self.blocks(item, walk_inlines);
                }
            }
            Block::DefinitionList(entries) => {
                for (term, defs) in entries {
                    if walk_inlines {
                        self.inlines(term);
                    }
                    for def in defs {
                        self.blocks(def, walk_inlines);
                    }
                }
            }
            Block::Table(table) => self.table(table, walk_inlines),
            Block::CodeBlock(..) | Block::RawBlock(..) | Block::HorizontalRule => {}
        }
    }

    fn header(&mut self, attr: &mut Attr, inlines: &mut Vec<Inline>, walk_inlines: bool) {
        if walk_inlines {
            self.inlines(inlines);
        }
        // Pandoc keeps the spaces that were next to the anchors.
        let mut found_anchors = Vec::new();
        if self.has_anchors {
            strip_anchors_recursive(inlines, &mut found_anchors);
            self.stripped += found_anchors.len();
        }

        if self.auto_ids && attr.id.is_empty() {
            let extensions = self.options.extensions;
            if try_fast_ascii_identifier(inlines, extensions, &mut self.scratch) {
                attr.id = self.id_set.unique(&self.scratch);
            } else {
                let base = auto_identifier(inlines, extensions);
                attr.id = self.id_set.unique(&base);
            }
        } else if attr.id.is_empty()
            && let Some(first) = found_anchors
                .iter()
                .find(|a| !a.eq_ignore_ascii_case("_GoBack"))
        {
            attr.id = first.clone();
        }

        if self.record_retarget && !attr.id.is_empty() {
            for bm in found_anchors {
                if bm != attr.id && !bm.eq_ignore_ascii_case("_GoBack") {
                    self.retarget.insert(bm, attr.id.clone());
                }
            }
        }
    }

    fn table(&mut self, table: &mut Table, walk_inlines: bool) {
        if walk_inlines && let Some(short) = &mut table.caption.short {
            self.inlines(short);
        }
        self.blocks(&mut table.caption.long, walk_inlines);
        for row in &mut table.head.rows {
            for cell in &mut row.cells {
                self.blocks(&mut cell.content, walk_inlines);
            }
        }
        for body in &mut table.bodies {
            for row in body.head.iter_mut().chain(body.body.iter_mut()) {
                for cell in &mut row.cells {
                    self.blocks(&mut cell.content, walk_inlines);
                }
            }
        }
        for row in &mut table.foot.rows {
            for cell in &mut row.cells {
                self.blocks(&mut cell.content, walk_inlines);
            }
        }
    }

    fn inlines(&mut self, inlines: &mut [Inline]) {
        for inl in inlines {
            match inl {
                Inline::Note(bs) => self.blocks(bs, true),
                Inline::Emph(v)
                | Inline::Strong(v)
                | Inline::Underline(v)
                | Inline::Strikeout(v)
                | Inline::Superscript(v)
                | Inline::Subscript(v)
                | Inline::SmallCaps(v)
                | Inline::Quoted(_, v) => self.inlines(v),
                Inline::Link(b) | Inline::Image(b) => {
                    let (_, v, _) = &mut **b;
                    self.inlines(v);
                }
                Inline::Span(b) => {
                    let (_, v) = &mut **b;
                    self.inlines(v);
                }
                Inline::Cite(b) => {
                    let (cites, v) = &mut **b;
                    for c in cites {
                        self.inlines(&mut c.prefix);
                        self.inlines(&mut c.suffix);
                    }
                    self.inlines(v);
                }
                Inline::Str(_)
                | Inline::Space
                | Inline::SoftBreak
                | Inline::LineBreak
                | Inline::Code(..)
                | Inline::Math(..)
                | Inline::RawInline(..) => {}
            }
        }
    }
}

/// Fast-path Pandoc `auto_identifier` for pure-ASCII plain headings, writing
/// directly into a single stack buffer without intermediate allocations.
/// Returns `false` if any non-ASCII character, `GfmAutoIdentifiers`, or
/// complex inline requires the full Unicode implementation.
fn try_fast_ascii_identifier(inlines: &[Inline], extensions: Extensions, out: &mut Text) -> bool {
    if extensions.contains(Extension::GfmAutoIdentifiers) {
        return false;
    }
    out.clear();
    let mut buf = [0u8; 128];
    let mut len = 0usize;
    let mut in_word = false;
    let mut need_dash = false;

    fn flush(buf: &[u8], len: &mut usize, out: &mut Text) {
        if *len > 0 {
            if let Ok(chunk) = std::str::from_utf8(buf.at(..*len)) {
                out.push_str(chunk);
            }
            *len = 0;
        }
    }

    fn feed_ascii(
        s: &str,
        buf: &mut [u8; 128],
        len: &mut usize,
        out: &mut Text,
        in_word: &mut bool,
        need_dash: &mut bool,
    ) -> bool {
        for &b in s.as_bytes() {
            if b >= 0x80 {
                return false;
            }
            if b <= b' ' && matches!(b, b' ' | b'\t'..=b'\r') {
                if *in_word {
                    *need_dash = true;
                    *in_word = false;
                }
            } else {
                let lb = b.to_ascii_lowercase();
                if matches!(lb, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.') {
                    if *need_dash {
                        if *len == buf.len() {
                            flush(buf, len, out);
                        }
                        *buf.at_mut(*len) = b'-';
                        *len += 1;
                        *need_dash = false;
                    }
                    if *len == buf.len() {
                        flush(buf, len, out);
                    }
                    *buf.at_mut(*len) = lb;
                    *len += 1;
                    *in_word = true;
                }
            }
        }
        true
    }

    fn walk(
        inlines: &[Inline],
        buf: &mut [u8; 128],
        len: &mut usize,
        out: &mut Text,
        in_word: &mut bool,
        need_dash: &mut bool,
    ) -> bool {
        for inl in inlines {
            match inl {
                Inline::Str(s) => {
                    if !feed_ascii(s, buf, len, out, in_word, need_dash) {
                        return false;
                    }
                }
                Inline::Code(b) => {
                    let (_, s) = &**b;
                    if !feed_ascii(s, buf, len, out, in_word, need_dash) {
                        return false;
                    }
                }
                Inline::Space | Inline::SoftBreak | Inline::LineBreak => {
                    if *in_word {
                        *need_dash = true;
                        *in_word = false;
                    }
                }
                Inline::Emph(v)
                | Inline::Strong(v)
                | Inline::Underline(v)
                | Inline::Strikeout(v)
                | Inline::SmallCaps(v)
                | Inline::Superscript(v)
                | Inline::Subscript(v) => {
                    if !walk(v, buf, len, out, in_word, need_dash) {
                        return false;
                    }
                }
                Inline::Link(b) => {
                    let (_, v, _) = &**b;
                    if !walk(v, buf, len, out, in_word, need_dash) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        true
    }

    if !walk(
        inlines,
        &mut buf,
        &mut len,
        out,
        &mut in_word,
        &mut need_dash,
    ) {
        return false;
    }
    if out.is_empty() {
        let slice = buf.at(..len);
        if let Some(start) = slice.iter().position(u8::is_ascii_lowercase)
            && let Ok(chunk) = std::str::from_utf8(slice.at(start..))
        {
            out.push_str(chunk);
        }
        return true;
    }
    flush(&buf, &mut len, out);
    match out.as_bytes().iter().position(|b| b.is_ascii_lowercase()) {
        Some(0) => {}
        Some(start) => {
            out.drain(..start);
        }
        None => out.clear(),
    }
    true
}
