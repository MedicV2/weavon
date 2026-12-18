use super::*;
use weavon_ast::slicing::EditExt as _;
use weavon_core::shared::{IntoText, text_from};

impl<'a> Parser<'a> {
    /// Reads blocks to the end of the input.
    pub(crate) fn document(&mut self) -> Parse<Vec<Block>> {
        let mut out = Vec::with_capacity((self.tokens.tokens.len() / 16).clamp(8, 4096));
        while !self.at_end() {
            let before_len = out.len();
            let before_refs = self.note_refs;
            self.block(&mut out)?;
            if self.note_refs != before_refs {
                self.note_ref_blocks.extend(before_len..out.len());
            }
        }
        Ok(fix_plains(out, false))
    }

    /// Reads the content of a block container whose open tag is the current token.
    pub(crate) fn blocks_in(&mut self, tag: &str) -> Parse<Vec<Block>> {
        self.nested(|parser| {
            parser.pos += 1;
            let mut out = Vec::new();
            while !parser.ends(tag) {
                parser.block(&mut out)?;
            }
            Ok(out)
        })
    }

    pub(super) fn block(&mut self, out: &mut Vec<Block>) -> Parse<()> {
        if self.spans.is_none() {
            return self.block_untracked(out);
        }
        let (start, before) = (self.pos, out.len());
        let mark = self.spans.as_ref().map(weavon_core::SpanRecorder::mark);
        self.block_untracked(out)?;
        match out.get(before..) {
            Some([block]) => self.record_span(Some(weavon_core::NodeKind::of_block(block)), start),
            _ => {
                if let (Some(recorder), Some(mark)) = (self.spans.as_mut(), mark) {
                    recorder.truncate(mark);
                }
            }
        }
        Ok(())
    }

    fn block_untracked(&mut self, out: &mut Vec<Block>) -> Parse<()> {
        self.step()?;
        let Some(kind) = self.peek() else {
            return Ok(());
        };
        match kind {
            CompactTokenView::Text(text) if is_blank(text) && self.mode == TextMode::Normal => {
                self.pos += 1;
                Ok(())
            }
            CompactTokenView::Open(name, attr_range) => self.block_element(name, attr_range, out),
            CompactTokenView::Close("html" | "body" | "head") => {
                self.pos += 1;
                Ok(())
            }
            _ => self.plain_or_raw(out),
        }
    }

    fn block_element(
        &mut self,
        name: &'a str,
        attr_range: AttrRange,
        out: &mut Vec<Block>,
    ) -> Parse<()> {
        if self.has(Extension::EpubHtmlExts)
            && self.has_epub_type_raw(attr_range)
            && (is_block_name(name) || is_either_name(name))
        {
            let clean = self.clean_attrs(attr_range);
            let kinds = attribute(&clean, "epub:type").unwrap_or_default();
            let rule: Option<BlockRule<Self>> = match kinds {
                "footnote" | "rearnote" => Some(Self::epub_note),
                "footnotes" | "rearnotes" => Some(Self::epub_notes_division),
                "toc" => Some(Self::epub_contents),
                _ if weavon_ast::is_name!(name, "section" | "aside" | "nav" | "article")
                    && kinds.contains("chapter") =>
                {
                    Some(Self::epub_chapter)
                }
                _ => None,
            };
            if let Some(rule) = rule {
                return self.attempt(out, rule);
            }
        }
        let divs = self.has(Extension::NativeDivs);
        match name {
            "html" | "body" => {
                self.set_lang(attr_range);
                if self.depth == 0 {
                    self.pos += 1;
                } else {
                    // Inside another element, the blocks of the element run
                    // to its close tag or to the end of the input. A stray
                    // close tag between them is skipped.
                    out.extend(self.blocks_in(name)?);
                }
                Ok(())
            }
            "!DOCTYPE" => {
                self.pos += 1;
                Ok(())
            }
            "head" => {
                self.head();
                Ok(())
            }
            "p" => self.attempt(out, Self::para),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => self.attempt(out, Self::header),
            "blockquote" => {
                let content = self.blocks_in("blockquote")?;
                out.push(Block::BlockQuote(fix_plains(content, false)));
                Ok(())
            }
            "pre" => self.attempt(out, Self::pre),
            "ul" | "ol" => self.attempt(out, Self::list),
            "dl" => self.attempt(out, Self::definition_list),
            "hr" => {
                self.pos += 1;
                self.skip_close("hr");
                out.push(Block::HorizontalRule);
                Ok(())
            }
            "table" => self.attempt(out, crate::table::table),
            // A `div` with the class `line-block` and other attributes is
            // unknown markup, also with `native_divs`.
            "div"
                if self.has(Extension::LineBlocks)
                    && self.raw_attr(attr_range, "class") == Some("line-block") =>
            {
                if attr_range.len() == 1 {
                    self.attempt(out, Self::line_block)
                } else {
                    self.raw_block(out);
                    Ok(())
                }
            }
            "div" | "section" | "header" | "aside" | "main"
                if divs || self.raw_attr(attr_range, "role") == Some("doc-endnotes") =>
            {
                self.attempt(out, Self::div)
            }
            "figure" => self.attempt(out, Self::figure),
            "script" if self.is_math_script() => self.plain_or_raw(out),
            "iframe" => self.iframe(attr_range, out),
            "script" | "style" | "textarea" => {
                let end = match name {
                    "script" => self.raw_element_end("script"),
                    "style" => self.raw_element_end("style"),
                    _ => self.raw_element_end("textarea"),
                };
                if let Some(raw) = self.skip_raw_escaped(end, name == "textarea") {
                    out.push(Block::raw_block(Format::new("html"), raw));
                }
                Ok(())
            }
            _ => self.plain_or_raw(out),
        }
    }

    pub(super) fn iframe(&mut self, attr_range: AttrRange, out: &mut Vec<Block>) -> Parse<()> {
        let Some(src) = self.raw_attr(attr_range, "src") else {
            return self.plain_or_raw(out);
        };
        if self.has(Extension::RawHtml) {
            return self.plain_or_raw(out);
        }
        let start = self.pos;
        let mut end = start + 1;
        while match self.view_at(end) {
            Some(CompactTokenView::Comment(_)) => true,
            Some(CompactTokenView::Text(text)) => is_blank(text),
            _ => false,
        } {
            end += 1;
            self.step()?;
        }
        match self.view_at(end) {
            Some(CompactTokenView::Close("iframe")) => {}
            None => {}
            _ => return self.plain_or_raw(out),
        }
        if src.is_empty() {
            self.skip_iframe(start, end);
            return Ok(());
        }
        let outcome = match self.iframes.entry(start) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let resolved = self
                    .base
                    .as_ref()
                    .and_then(|base| resolve_against(&base.parts(), src));
                let Some(read) = &mut self.read_iframe else {
                    return self.plain_or_raw(out);
                };
                let depth = self.max_depth.saturating_sub(self.depth + 1);
                entry.insert(read(resolved.as_deref().unwrap_or(src), depth))
            }
        };
        self.logs
            .extend(outcome.logs.iter().cloned().map(|log| (start, log)));
        if outcome.block.is_some() {
            // Insert the child after this document has resolved its headings
            // and notes. The child has its own identifiers and note references.
            use std::fmt::Write as _;
            let mut idx = Text::default();
            let _ = write!(idx, "{start}");
            out.push(Block::raw_block(Format::new(IFRAME_FORMAT), idx));
        } else {
            self.skip_iframe(start, end);
        }
        self.pos = (end + 1).min(self.tokens.tokens.len());
        Ok(())
    }

    fn skip_iframe(&mut self, start: usize, end: usize) {
        let mut raw = String::new();
        self.render(start, &mut raw);
        raw.push_str("</iframe>");
        let position = self.position(end.min(self.tokens.tokens.len() - 1));
        self.logs
            .push((start, LogMessage::SkippedContent(text_from(&raw), position)));
        self.pos = (end + 1).min(self.tokens.tokens.len());
    }

    pub(crate) fn resolve_iframes(&self, blocks: &mut Vec<Block>) {
        if self.iframes.is_empty() {
            return;
        }
        weavon_ast::walk::walk_blocks_mut(blocks, |block| {
            if let Block::RawBlock(b) = block
                && b.0.0 == IFRAME_FORMAT
                && let Ok(index) = b.1.parse::<usize>()
                && let Some(child) = self
                    .iframes
                    .get(&index)
                    .and_then(|entry| entry.block.as_ref())
            {
                *block = child.clone();
            }
        });
    }

    /// Runs a block rule. When the rule fails, the tag is unknown markup.
    fn attempt(
        &mut self,
        out: &mut Vec<Block>,
        rule: fn(&mut Self, &mut Vec<Block>) -> Parse<()>,
    ) -> Parse<()> {
        let saved = out.len();
        match self.try_rule(FAILED_BLOCK, |parser| rule(parser, out)) {
            Ok(()) => {}
            Err(Stop::Fail) => {
                out.truncate(saved);
                self.raw_block(out);
            }
            Err(stop) => {
                out.truncate(saved);
                return Err(stop);
            }
        }
        Ok(())
    }

    /// Reads inlines as a `Plain` block, or one tag as unknown markup.
    fn plain_or_raw(&mut self, out: &mut Vec<Block>) -> Parse<()> {
        let start = self.pos;
        let was_plain = std::mem::replace(&mut self.in_plain, true);
        let mut inlines = self.take_inlines();
        let result = loop {
            if self.at_end() {
                break Ok(());
            }
            match self.inline(&mut inlines) {
                Ok(()) => {}
                Err(Stop::Fail) => break Ok(()),
                Err(stop) => break Err(stop),
            }
        };
        self.in_plain = was_plain;
        if let Err(stop) = result {
            self.recycle_inlines(inlines);
            return Err(stop);
        }
        if self.pos == start {
            self.recycle_inlines(inlines);
            self.raw_block(out);
            return Ok(());
        }
        let exact = self.finish_inlines_trimmed(inlines);
        if !exact.is_empty() {
            out.push(Block::Plain(exact));
        }
        Ok(())
    }

    /// Consumes one tag as unknown markup at block level.
    fn raw_block(&mut self, out: &mut Vec<Block>) {
        let silent = matches!(
            self.peek(),
            Some(CompactTokenView::Open("!DOCTYPE" | "?xml", _))
        );
        if silent {
            self.pos += 1;
            return;
        }
        if let Some(raw) = self.skip_raw(self.pos + 1) {
            out.push(Block::raw_block(Format::new("html"), raw));
        }
    }

    pub(super) fn skip_close(&mut self, name: &str) {
        if matches!(self.peek(), Some(CompactTokenView::Close(close)) if close == name) {
            self.pos += 1;
        }
    }

    fn para(&mut self, out: &mut Vec<Block>) -> Parse<()> {
        let exact = self.inlines_in_trimmed_exact("p")?;
        if !exact.is_empty() || self.has(Extension::EmptyParagraphs) {
            out.push(Block::Para(exact));
        }
        Ok(())
    }

    fn header(&mut self, out: &mut Vec<Block>) -> Parse<()> {
        let Some(CompactTokenView::Open(name, attr_range)) = self.peek() else {
            return Err(Stop::Fail);
        };
        let level = match name.as_bytes() {
            [b'h', d @ b'1'..=b'6'] => i64::from(d - b'0'),
            _ => return Err(Stop::Fail),
        };
        let attr = match self.tokens.raw_attrs(attr_range) {
            [] => Attr::default(),
            [a] if self.tokens.resolve(self.input, a.key) == "id" => Attr::new(
                self.tokens.resolve(self.input, a.value),
                Vec::new(),
                Vec::new(),
            ),
            _ => {
                let clean = self.clean_attrs(attr_range);
                let mut attr = to_attr(&clean);
                // A heading does not take its `epub:type` values as classes.
                let types = attribute(&clean, "epub:type")
                    .map_or(0, |types| types.split_whitespace().count());
                attr.classes.truncate(attr.classes.len() - types);
                attr
            }
        };
        let exact = self.inlines_in_trimmed_exact(name)?;
        let closed = matches!(
            self.view_at(self.pos.wrapping_sub(1)),
            Some(CompactTokenView::Close(close)) if close == name
        );
        self.heading_ends
            .push(if closed { self.pos - 1 } else { self.pos });
        if self.depth > 0 {
            self.has_nested_headings = true;
        }
        out.push(Block::header(level, attr, exact));
        Ok(())
    }

    fn div(&mut self, out: &mut Vec<Block>) -> Parse<()> {
        let Some(CompactTokenView::Open(name, attr_range)) = self.peek() else {
            return Err(Stop::Fail);
        };
        let clean = self.clean_attrs(attr_range);
        let mut attr = to_attr(&clean);
        if attribute(&clean, "role") == Some("doc-endnotes") {
            return self.endnotes(name, attr, out);
        }
        match name {
            "section" | "header" | "aside" => attr.classes.insert(0, text_from(name)),
            "main" if attr.get("role").is_none() => {
                attr.attributes
                    .insert_at(0, ("role".into_text(), "main".into_text()));
            }
            _ => {}
        }
        if attr.get("role") == Some("main") {
            self.has_main_div = true;
        }
        let content = self.blocks_in(name)?;
        if !attr.id.is_empty() && matches!(content.first(), Some(Block::Header(_))) {
            self.has_id_div = true;
        }
        out.push(Block::div(attr, content));
        Ok(())
    }

    /// A block or either element whose `epub:type` is exactly `footnote` or
    /// `rearnote`: its blocks are the note with its identifier, also without
    /// `native_divs`.
    fn epub_note(&mut self, _out: &mut Vec<Block>) -> Parse<()> {
        let Some(CompactTokenView::Open(name, attr_range)) = self.peek() else {
            return Err(Stop::Fail);
        };
        let id = text_from(attribute(&self.clean_attrs(attr_range), "id").unwrap_or_default());
        let first = self.heading_ends.len();
        let refs_before = self.note_refs;
        let content = self.blocks_in(name)?;
        let headings = first..self.heading_ends.len();
        let has_refs = self.note_refs > refs_before;
        self.notes
            .push((NoteOwner::Note(id), content, headings, has_refs));
        Ok(())
    }

    /// A block or either element whose `epub:type` is exactly `footnotes` or
    /// `rearnotes`: a `Div` without the element name as a class, also
    /// without `native_divs`, and nothing when it has no blocks.
    fn epub_notes_division(&mut self, out: &mut Vec<Block>) -> Parse<()> {
        let Some(CompactTokenView::Open(name, attr_range)) = self.peek() else {
            return Err(Stop::Fail);
        };
        let attr = to_attr(&self.clean_attrs(attr_range));
        self.endnotes(name, attr, out)
    }

    /// A block or either element whose `epub:type` is exactly `toc`: Pandoc
    /// drops it with its content.
    fn epub_contents(&mut self, _out: &mut Vec<Block>) -> Parse<()> {
        let Some(CompactTokenView::Open(name, _)) = self.peek() else {
            return Err(Stop::Fail);
        };
        self.blocks_in(name)?;
        Ok(())
    }

    /// A `section`, `aside`, `nav` or `article` whose `epub:type` contains
    /// `chapter`: its blocks without a `Div`.
    fn epub_chapter(&mut self, out: &mut Vec<Block>) -> Parse<()> {
        let Some(CompactTokenView::Open(name, _)) = self.peek() else {
            return Err(Stop::Fail);
        };
        out.append(&mut self.blocks_in(name)?);
        Ok(())
    }

    /// The section of the notes that the HTML writer of Pandoc makes: each
    /// list item with an identifier is a note. The rest stays in a `Div`.
    fn endnotes(&mut self, name: &str, attr: Attr, out: &mut Vec<Block>) -> Parse<()> {
        let content = self.nested(|parser| {
            parser.pos += 1;
            let mut content = Vec::new();
            while !parser.ends(name) {
                parser.step()?;
                match parser.peek() {
                    Some(CompactTokenView::Open("ol", _)) => {
                        parser.attempt(&mut content, Self::note_list)?;
                    }
                    Some(CompactTokenView::Open("hr", _)) => {
                        parser.pos += 1;
                        parser.skip_close("hr");
                    }
                    _ => parser.block(&mut content)?,
                }
            }
            Ok(content)
        })?;
        if !content.is_empty() {
            out.push(Block::div(attr, content));
        }
        Ok(())
    }

    /// The `ol` of a note section. Each item with an identifier is a note,
    /// and the content between the items is dropped. The headings in the
    /// dropped blocks take identifiers, except a heading that is a block of
    /// the list after the first item.
    ///
    /// At the start of the list, after an item or directly after a block, a
    /// close tag fails the list. After an item or a block that follows an
    /// item, text fails the list, an element whose close tag comes next is
    /// skipped, and the open tag of another inline element is skipped and
    /// starts inline content.
    /// The close tag of the list after that inline content fails the list,
    /// and so does an `hr` without its close tag after the first item. The
    /// list needs its close tag. When the list fails, its tags are unknown
    /// markup.
    fn note_list(&mut self, _out: &mut Vec<Block>) -> Parse<()> {
        self.nested(|parser| {
            parser.pos += 1;
            if matches!(parser.peek(), Some(CompactTokenView::Text(text)) if is_blank(text)) {
                parser.pos += 1;
            }
            let (mut after_item, mut inline) = (false, false);
            let mut dropped = Vec::new();
            while !parser.ends("ol") {
                parser.step()?;
                let Some(token) = parser.peek() else {
                    continue;
                };
                let closed = matches!(
                    (token, parser.view_at(parser.pos + 1)),
                    (CompactTokenView::Open(name, _), Some(CompactTokenView::Close(close)))
                        if name == close
                );
                let headings = parser.heading_ends.len();
                match token {
                    CompactTokenView::Open("li", attr_range) => {
                        let id = text_from(
                            attribute(&parser.clean_attrs(attr_range), "id").unwrap_or_default(),
                        );
                        let refs_before = parser.note_refs;
                        let content = parser.blocks_in("li")?;
                        if !id.is_empty() {
                            let headings = headings..parser.heading_ends.len();
                            let has_refs = parser.note_refs > refs_before;
                            parser
                                .notes
                                .push((NoteOwner::Note(id), content, headings, has_refs));
                        }
                        (after_item, inline) = (true, false);
                        continue;
                    }
                    CompactTokenView::Comment(_) => parser.pos += 1,
                    CompactTokenView::Open("hr", _) if after_item && !closed => {
                        return Err(Stop::Fail);
                    }
                    CompactTokenView::Open(name, _)
                        if is_block_name(name) || is_either_name(name) =>
                    {
                        parser.block(&mut dropped)?;
                        inline = false;
                    }
                    _ if inline => parser.block(&mut dropped)?,
                    CompactTokenView::Text(text) if after_item && is_blank(text) => parser.pos += 1,
                    CompactTokenView::Close(_) => return Err(Stop::Fail),
                    CompactTokenView::Text(_) if after_item => return Err(Stop::Fail),
                    CompactTokenView::Open(..) if after_item && closed => parser.pos += 2,
                    CompactTokenView::Open(..) if after_item => {
                        parser.pos += 1;
                        inline = true;
                    }
                    _ => {
                        parser.block(&mut dropped)?;
                        inline = true;
                    }
                }
                let heading = matches!(token, CompactTokenView::Open(name, _) if is_heading(name));
                if after_item && heading {
                    parser.heading_ends.truncate(headings);
                } else if parser.heading_ends.len() > headings {
                    let headings = headings..parser.heading_ends.len();
                    let blocks = std::mem::take(&mut dropped);
                    let owner = NoteOwner::DroppedFromNoteList;
                    parser.notes.push((owner, blocks, headings, false));
                }
                dropped.clear();
            }
            if parser.ended_at_eof || after_item && inline {
                return Err(Stop::Fail);
            }
            Ok(())
        })
    }

    fn set_lang(&mut self, attr_range: AttrRange) {
        let attrs = self.clean_attrs(attr_range);
        if let Some(lang) = attribute(&attrs, "lang") {
            let mut inlines = self.take_inlines();
            text_inlines(lang, TextMode::Attribute, Extensions::empty(), &mut inlines);
            let exact = self.finish_inlines(inlines);
            self.set_meta("lang", MetaValue::MetaInlines(exact), true);
        }
        if self.preserve_dir
            && let Some(dir) = attribute(&attrs, "dir")
            && !dir.trim().is_empty()
        {
            let mut inlines = self.take_inlines();
            text_inlines(dir, TextMode::Attribute, Extensions::empty(), &mut inlines);
            let exact = self.finish_inlines(inlines);
            self.set_meta("dir", MetaValue::MetaInlines(exact), true);
        }
    }

    fn set_meta(&mut self, key: &str, value: MetaValue, replace: bool) {
        let known = self
            .meta_index
            .get(key)
            .and_then(|index| self.meta.get_mut(*index));
        let Some(entry) = known else {
            self.meta_index.insert(text_from(key), self.meta.len());
            self.meta.push((text_from(key), value));
            return;
        };
        if replace {
            entry.1 = value;
            return;
        }
        match &mut entry.1 {
            MetaValue::MetaList(list) => list.push(value),
            old => {
                let first = std::mem::replace(old, MetaValue::MetaList(Vec::new()));
                *old = MetaValue::MetaList(vec![first, value]);
            }
        }
    }

    /// Reads the `head` element at the current token: the title, the `meta`
    /// elements with a name and a content, and the `base` element.
    fn head(&mut self) {
        self.pos += 1;
        while let Some(kind) = self.peek() {
            match kind {
                CompactTokenView::Close("head") => {
                    self.pos += 1;
                    return;
                }
                CompactTokenView::Open("body", _) => return,
                CompactTokenView::Close("td" | "th") => return,
                CompactTokenView::Open(name, attr_range) => {
                    // A title needs its close tag inside the head element.
                    let closed_title = name == "title"
                        && match (self.next_close("title"), self.next_close("head")) {
                            (Some(title_end), Some(head_end)) => title_end < head_end,
                            (Some(_), None) => true,
                            (None, _) => false,
                        };
                    self.pos += 1;
                    match name {
                        "title" if closed_title => {
                            // The title ends at the first open tag. A comment
                            // or a close tag before it is raw HTML.
                            let mut inlines = self.take_inlines();
                            let mut failed = false;
                            loop {
                                match self.peek() {
                                    // The close tag of a table cell ends the
                                    // head, and the title has no value.
                                    Some(CompactTokenView::Close("td" | "th")) => {
                                        self.recycle_inlines(inlines);
                                        return;
                                    }
                                    Some(CompactTokenView::Text(text)) => {
                                        self.pos += 1;
                                        self.text(text, &mut inlines);
                                    }
                                    Some(CompactTokenView::Comment(_)) => {
                                        self.raw_inline(&mut inlines);
                                    }
                                    // The close tag of a block: the title has no value.
                                    Some(CompactTokenView::Close(name))
                                        if is_block_name(name)
                                            && !weavon_ast::is_name!(
                                                name,
                                                "title" | "script" | "style" | "?xml"
                                            ) =>
                                    {
                                        failed = true;
                                        break;
                                    }
                                    Some(CompactTokenView::Close(name)) if name != "title" => {
                                        self.raw_inline(&mut inlines);
                                    }
                                    _ => break,
                                }
                            }
                            if !failed {
                                let exact = self.finish_inlines_trimmed(inlines);
                                let title = MetaValue::MetaInlines(exact);
                                self.set_meta("title", title, true);
                            } else {
                                self.recycle_inlines(inlines);
                            }
                        }
                        "meta" => {
                            let clean = self.clean_attrs(attr_range);
                            let name = attribute(&clean, "name").unwrap_or_default();
                            if !name.is_empty() {
                                let content = attribute(&clean, "content").unwrap_or_default();
                                let mut inlines = self.take_inlines();
                                text_inlines(
                                    content,
                                    TextMode::Attribute,
                                    Extensions::empty(),
                                    &mut inlines,
                                );
                                let exact = self.finish_inlines(inlines);
                                let value = MetaValue::MetaInlines(exact);
                                self.set_meta(name, value, false);
                            }
                        }
                        "base" => {
                            let clean = self.clean_attrs(attr_range);
                            if let Some(href) = attribute(&clean, "href") {
                                self.base = uri_parts(href).map(|parts| BaseUri::new(&parts));
                            }
                        }
                        _ => {}
                    }
                }
                _ => self.pos += 1,
            }
        }
    }
}
