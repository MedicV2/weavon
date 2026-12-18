//! ODF `<office:text>` DOM to Pandoc AST converter (shared by `odt` and `fodt`).
//!
//! All loops and recursions enforce `Context::limits` (`max_nesting_depth`,
//! `max_table_cells`, `max_resource_size`, `max_input_size`) without panics.

mod inlines;
mod tables_and_lists;

use std::collections::HashMap;

use crate::CrateResult as Result;
use weavon_archive::xml::{XmlElement, XmlNode};
use weavon_archive::zip::Archive;
use weavon_ast::{Attr, Block, Caption, Inline, Meta, Pandoc};
use weavon_core::shared::{IdentifierSet, auto_identifier, stringify};
use weavon_core::{Context, Error, ReaderOptions};

use self::inlines::{
    apply_text_props, is_effectively_empty, normalize_inlines, strip_leading_caption_separator,
};
use crate::ns::{DRAW, OFFICE, TABLE, TEXT, is_el};
use crate::reader::styles::StyleTable;

/// Converts an already-parsed `<office:text>` element + [`StyleTable`] into a [`Pandoc`] document.
pub(super) fn convert_office_text(
    office_text: &XmlElement,
    styles: &StyleTable,
    archive: Option<&mut Archive<'_>>,
    is_fodt: bool,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let max_depth = context.limits.max_nesting_depth;
    let max_spaces = usize::try_from(
        context
            .limits
            .max_input_size
            .min(context.limits.max_resource_size)
            .min(1_000_000),
    )
    .unwrap_or(1_000_000);

    let mut conv = Converter {
        styles,
        archive,
        is_fodt,
        options,
        context,
        max_depth,
        bookmark_ids: HashMap::new(),
        bookmark_count: 0,
        used_heading_ids: IdentifierSet::new(),
        table_cells_used: 0,
        repeat: 1,
        repeated_bytes: 0,
        spaces_emitted: 0,
        max_spaces,
        fodt_image_count: 0,
        list_next_by_style: Vec::new(),
        list_next_by_id: Vec::new(),
        last_list_next: Vec::new(),
    };

    conv.collect_bookmarks(office_text)?;
    let blocks = conv.convert_blocks(office_text, 0)?;

    Ok(Pandoc {
        meta: Meta::default(),
        blocks,
    })
}

struct Converter<'a, 'b> {
    styles: &'a StyleTable,
    archive: Option<&'a mut Archive<'b>>,
    is_fodt: bool,
    options: &'a ReaderOptions,
    context: &'a mut Context,
    max_depth: usize,
    bookmark_ids: HashMap<String, String>,
    bookmark_count: usize,
    used_heading_ids: IdentifierSet,
    table_cells_used: usize,
    repeat: usize,
    repeated_bytes: usize,
    spaces_emitted: usize,
    max_spaces: usize,
    fodt_image_count: usize,
    /// Tracks next item number for `(list_style_name, level)` for `continue-numbering`.
    list_next_by_style: Vec<((String, usize), i64)>,
    /// Tracks next item number by list `xml:id` for `continue-list`.
    list_next_by_id: Vec<(String, i64)>,
    /// Fallback last list next number by level.
    last_list_next: Vec<(usize, i64)>,
}

enum RawBlock {
    Block(Block),
    /// A paragraph with the `Table` style that can attach to an adjacent table.
    CaptionCandidate(Vec<Inline>, bool),
    CodeLine(String),
    QuotePara(Vec<Inline>),
}

impl<'a, 'b> Converter<'a, 'b> {
    fn check_depth(&self, depth: usize) -> Result<()> {
        if depth > self.max_depth {
            return Err(crate::BoxError::from(Error::Parse(
                weavon_core::shared::text_owned(weavon_data::wrap_u64(
                    "ODT document nesting exceeded limit of ",
                    (self.max_depth) as u64,
                    " levels",
                )),
            )));
        }
        Ok(())
    }

    fn charge_table_cells(&mut self, count: usize) -> Result<()> {
        self.table_cells_used = self
            .table_cells_used
            .saturating_add(count.saturating_mul(self.repeat));
        if self.table_cells_used > self.context.limits.max_table_cells {
            return Err(crate::BoxError::from(Error::Parse(
                weavon_core::shared::text_owned(weavon_data::prefix_u64(
                    "ODT table cell count exceeded limit of ",
                    (self.context.limits.max_table_cells) as u64,
                )),
            )));
        }
        Ok(())
    }

    fn charge_spaces(&mut self, count: usize) -> Result<()> {
        self.spaces_emitted = self
            .spaces_emitted
            .saturating_add(count.saturating_mul(self.repeat));
        if self.spaces_emitted > self.max_spaces {
            return Err(crate::BoxError::from(Error::Parse(
                weavon_core::shared::text_owned(weavon_data::prefix_u64(
                    "ODT repeated space count exceeded limit of ",
                    (self.max_spaces) as u64,
                )),
            )));
        }
        Ok(())
    }

    fn charge_repeated_bytes(&mut self, bytes: usize) -> Result<()> {
        if self.repeat > 1 {
            self.repeated_bytes = self
                .repeated_bytes
                .saturating_add(bytes.saturating_mul(self.repeat));
            let limit = self.context.limits.max_resource_size.min(64 << 20);
            if self.repeated_bytes as u64 > limit {
                return Err(crate::BoxError::from(Error::Parse(
                    weavon_core::shared::text_owned(weavon_data::wrap_u64(
                        "ODT repeated content exceeded limit of ",
                        limit,
                        " bytes",
                    )),
                )));
            }
        }
        Ok(())
    }

    fn charge_repeated_element(&mut self, element: &XmlElement) -> Result<()> {
        if self.repeat > 1 {
            let bytes = element.attrs.iter().fold(128usize, |total, (_, value)| {
                total.saturating_add(value.len())
            });
            self.charge_repeated_bytes(bytes)?;
        }
        Ok(())
    }

    fn with_repeat<T>(
        &mut self,
        repeat: usize,
        convert: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let previous = self.repeat;
        self.repeat = previous.saturating_mul(repeat);
        let result = convert(self);
        self.repeat = previous;
        result
    }

    /// Iterative pre-pass assigning Pandoc's sequential `"anchor"`, `"anchor-1"`, ...
    /// identifiers to all `<text:bookmark>` and `<text:bookmark-start>` elements.
    fn collect_bookmarks(&mut self, root: &XmlElement) -> Result<()> {
        let mut stack: Vec<(&XmlElement, usize)> = vec![(root, 0)];
        while let Some((el, depth)) = stack.pop() {
            self.check_depth(depth)?;
            if is_ignored_container(el) {
                continue;
            }
            if (is_el(el, TEXT, "bookmark") || is_el(el, TEXT, "bookmark-start"))
                && let Some(name) = el.attr(TEXT, "name")
                && !self.bookmark_ids.contains_key(name)
            {
                let id = if self.bookmark_count == 0 {
                    "anchor".to_owned()
                } else {
                    weavon_data::prefix_u64("anchor-", (self.bookmark_count) as u64)
                };
                self.bookmark_count += 1;
                self.bookmark_ids.insert(name.to_owned(), id);
            }
            for child in el.elements().collect::<Vec<_>>().into_iter().rev() {
                stack.push((child, depth + 1));
            }
        }
        Ok(())
    }

    fn convert_blocks(&mut self, container: &XmlElement, depth: usize) -> Result<Vec<Block>> {
        self.check_depth(depth)?;
        let mut raw_blocks: Vec<RawBlock> = Vec::new();
        for child in container.elements() {
            if is_ignored_container(child) {
                continue;
            }
            self.convert_block_element(child, depth + 1, &mut raw_blocks)?;
        }
        Ok(merge_raw_blocks(raw_blocks))
    }

    fn convert_block_element(
        &mut self,
        el: &XmlElement,
        depth: usize,
        out: &mut Vec<RawBlock>,
    ) -> Result<()> {
        self.check_depth(depth)?;
        self.charge_repeated_element(el)?;
        if is_el(el, TEXT, "p") {
            self.convert_paragraph(el, depth, out)?;
        } else if is_el(el, TEXT, "h") {
            let level = el
                .attr(TEXT, "outline-level")
                .and_then(|s| weavon_data::parse_i64(s.trim()))
                .unwrap_or(1);
            let inlines = self.convert_inlines(el, depth + 1)?;
            let id = self.make_heading_id(&inlines);
            out.push(RawBlock::Block(Block::header(
                level,
                Attr::new(id, Vec::new(), Vec::new()),
                inlines,
            )));
        } else if is_el(el, TEXT, "list") {
            let blocks = self.convert_list(el, None, 1, depth + 1)?;
            out.extend(blocks.into_iter().map(RawBlock::Block));
        } else if is_el(el, TABLE, "table") {
            let table = self.convert_table(el, depth + 1)?;
            out.push(RawBlock::Block(Block::Table(Box::new(table))));
        } else if is_el(el, TEXT, "section") {
            let inner = self.convert_blocks(el, depth + 1)?;
            out.push(RawBlock::Block(Block::div(Attr::default(), inner)));
        } else if is_el(el, DRAW, "frame") {
            if let Some(fig) = self.try_frame_as_figure(el, depth + 1)? {
                out.push(RawBlock::Block(fig));
            } else {
                let mut inlines = Vec::new();
                self.convert_frame(el, depth + 1, &mut inlines)?;
                if !inlines.is_empty() {
                    out.push(RawBlock::Block(Block::Para(inlines)));
                }
            }
        }
        Ok(())
    }

    fn convert_paragraph(
        &mut self,
        el: &XmlElement,
        depth: usize,
        out: &mut Vec<RawBlock>,
    ) -> Result<()> {
        let style_name = el.attr(TEXT, "style-name");
        let flags = style_name
            .map(|name| self.styles.paragraph_flags(name))
            .unwrap_or_default();

        // Preformatted code block paragraph.
        // Pandoc reads its inlines and keeps their plain text, so a line
        // break or a tab becomes one space.
        if flags.preformatted {
            let inlines = self.convert_inlines(el, depth + 1)?;
            out.push(RawBlock::CodeLine((stringify(&inlines)).into_string()));
            return Ok(());
        }

        if let Some(fig) = self.try_para_as_figure(el, depth + 1)? {
            out.push(RawBlock::Block(fig));
            return Ok(());
        }

        let mut inlines = self.convert_inlines(el, depth + 1)?;
        let props = style_name
            .map(|sn| self.styles.direct_text_props(sn))
            .unwrap_or_default();
        inlines = apply_text_props(inlines, props);

        if flags.blockquote {
            out.push(RawBlock::QuotePara(inlines));
        } else if style_name == Some("Table") {
            let non_empty = !is_effectively_empty(&inlines);
            out.push(RawBlock::CaptionCandidate(inlines, non_empty));
        } else {
            let para = Block::Para(inlines);
            let mut attributes = Vec::new();
            if self.context.compat_mode().is_native()
                && let Some(direction) = flags.direction
            {
                attributes.push(("dir".into(), direction.into()));
            }
            if self
                .options
                .extensions
                .contains(weavon_core::Extension::Styles)
                && let Some(custom) =
                    style_name.and_then(|sn| self.styles.custom_style_name(sn, self.max_depth))
            {
                attributes.push((
                    "custom-style".into(),
                    weavon_core::shared::text_owned(custom),
                ));
            }
            let block = if attributes.is_empty() {
                para
            } else {
                Block::div(Attr::new("", Vec::new(), attributes), vec![para])
            };
            out.push(RawBlock::Block(block));
        }
        Ok(())
    }

    fn make_heading_id(&mut self, inlines: &[Inline]) -> String {
        let base = auto_identifier(inlines, self.options.extensions);
        (self.used_heading_ids.unique(&base)).into_string()
    }

    fn try_para_as_figure(&mut self, p: &XmlElement, depth: usize) -> Result<Option<Block>> {
        let mut frame: Option<&XmlElement> = None;
        for node in &p.children {
            match node {
                XmlNode::Text(t) if t.trim().is_empty() => {}
                XmlNode::Element(el) if is_el(el, DRAW, "frame") && frame.is_none() => {
                    frame = Some(el);
                }
                _ => return Ok(None),
            }
        }
        let Some(frame) = frame else {
            return Ok(None);
        };
        self.try_frame_as_figure(frame, depth + 1)
    }

    /// Checks if `<draw:frame>` contains a `<draw:text-box>` whose content is a
    /// captioned image (`<text:p><draw:frame><draw:image/></draw:frame>Caption...</text:p>`).
    fn try_frame_as_figure(&mut self, frame: &XmlElement, depth: usize) -> Result<Option<Block>> {
        self.check_depth(depth)?;
        let Some(textbox) = frame.child(DRAW, "text-box") else {
            return Ok(None);
        };
        let paras: Vec<&XmlElement> = textbox.elements().filter(|e| is_el(e, TEXT, "p")).collect();
        if paras.len() != 1 {
            return Ok(None);
        }
        let p = paras[0];
        let mut inner_frame: Option<&XmlElement> = None;
        let mut after_nodes: Vec<&XmlNode> = Vec::new();
        for node in &p.children {
            if inner_frame.is_none() {
                match node {
                    XmlNode::Text(t) if t.trim().is_empty() => {}
                    XmlNode::Element(e) if is_el(e, DRAW, "frame") => {
                        inner_frame = Some(e);
                    }
                    _ => return Ok(None),
                }
            } else {
                after_nodes.push(node);
            }
        }
        let Some(inner_frame) = inner_frame else {
            return Ok(None);
        };
        let Some(img) = inner_frame.child(DRAW, "image") else {
            return Ok(None);
        };
        let Some((img_attr, img_target)) = self.extract_frame_image(inner_frame, img)? else {
            return Ok(None);
        };

        // Convert all trailing caption nodes (for `Image` alt text) AND track
        // whether a `<text:sequence>` splits off a label prefix (like `"Abbildung 1: "`).
        let mut full_alt = Vec::new();
        let mut after_seq: Option<Vec<Inline>> = None;
        for &node in &after_nodes {
            match node {
                XmlNode::Element(e) if is_el(e, TEXT, "sequence") => {
                    self.convert_inline_element(e, depth + 1, &mut full_alt)?;
                    after_seq = Some(Vec::new());
                }
                _ => {
                    let mut chunk = Vec::new();
                    self.convert_inline_node(node, depth + 1, &mut chunk)?;
                    full_alt.extend(chunk.clone());
                    if let Some(ref mut post) = after_seq {
                        post.extend(chunk);
                    }
                }
            }
        }
        let full_alt = normalize_inlines(full_alt);
        let caption_inlines = if let Some(post) = after_seq {
            let trimmed = strip_leading_caption_separator(normalize_inlines(post));
            if trimmed.is_empty() {
                full_alt.clone()
            } else {
                trimmed
            }
        } else {
            full_alt.clone()
        };

        let alt = self.image_description(inner_frame).unwrap_or(full_alt);
        let image = Inline::image(img_attr, alt, img_target);
        Ok(Some(Block::figure(
            Attr::default(),
            Caption {
                short: None,
                long: vec![Block::Plain(caption_inlines)],
            },
            vec![Block::Plain(vec![image])],
        )))
    }
}

/// Elements under `<office:text>` that Pandoc's ODT reader ignores completely.
fn is_ignored_container(el: &XmlElement) -> bool {
    is_el(el, TEXT, "sequence-decls")
        || is_el(el, TEXT, "variable-decls")
        || is_el(el, TEXT, "user-field-decls")
        || is_el(el, TEXT, "tracked-changes")
        || is_el(el, TEXT, "table-of-content")
        || is_el(el, TEXT, "illustration-index")
        || is_el(el, TEXT, "table-index")
        || is_el(el, TEXT, "object-index")
        || is_el(el, TEXT, "user-index")
        || is_el(el, TEXT, "alphabetical-index")
        || is_el(el, TEXT, "bibliography")
        || is_el(el, OFFICE, "forms")
        || is_el(el, OFFICE, "annotation")
}

/// Linear-time merging of `RawBlock`s:
/// - Consecutive `CodeLine`s merge into one `Block::CodeBlock`.
/// - Consecutive `QuotePara`s merge into one `Block::BlockQuote`.
/// - Non-empty `CaptionCandidate` immediately before or after a `Block::Table`
///   attaches as that table's `Caption`.
fn merge_raw_blocks(raw: Vec<RawBlock>) -> Vec<Block> {
    enum Mid {
        Block(Block),
        Caption(Vec<Inline>, bool),
    }
    let mut mid: Vec<Mid> = Vec::with_capacity(raw.len());
    let mut code_lines: Vec<String> = Vec::new();
    let mut quote_paras: Vec<Block> = Vec::new();

    let flush_code = |code_lines: &mut Vec<String>, mid: &mut Vec<Mid>| {
        if !code_lines.is_empty() {
            let text = code_lines.join("\n");
            code_lines.clear();
            mid.push(Mid::Block(Block::code_block(
                Attr::default(),
                weavon_core::shared::text_owned(text),
            )));
        }
    };
    let flush_quote = |quote_paras: &mut Vec<Block>, mid: &mut Vec<Mid>| {
        if !quote_paras.is_empty() {
            let blocks = std::mem::take(quote_paras);
            mid.push(Mid::Block(Block::BlockQuote(blocks)));
        }
    };

    for item in raw {
        match item {
            RawBlock::CodeLine(line) => {
                flush_quote(&mut quote_paras, &mut mid);
                code_lines.push(line);
            }
            RawBlock::QuotePara(inlines) => {
                flush_code(&mut code_lines, &mut mid);
                quote_paras.push(Block::Para(inlines));
            }
            RawBlock::CaptionCandidate(inlines, non_empty) => {
                flush_code(&mut code_lines, &mut mid);
                flush_quote(&mut quote_paras, &mut mid);
                mid.push(Mid::Caption(inlines, non_empty));
            }
            RawBlock::Block(b) => {
                flush_code(&mut code_lines, &mut mid);
                flush_quote(&mut quote_paras, &mut mid);
                mid.push(Mid::Block(b));
            }
        }
    }
    flush_code(&mut code_lines, &mut mid);
    flush_quote(&mut quote_paras, &mut mid);

    let mut out: Vec<Block> = Vec::with_capacity(mid.len());
    let mut iter = mid.into_iter().peekable();
    while let Some(item) = iter.next() {
        match item {
            Mid::Caption(inlines, true) => {
                if let Some(Block::Table(table)) = out.last_mut()
                    && table.caption.long.is_empty()
                {
                    table.caption.long = vec![Block::Para(inlines)];
                    continue;
                }
                if let Some(Mid::Block(Block::Table(_))) = iter.peek()
                    && let Some(Mid::Block(Block::Table(mut table))) = iter.next()
                {
                    if table.caption.long.is_empty() {
                        table.caption.long = vec![Block::Para(inlines)];
                        out.push(Block::Table(table));
                        continue;
                    }
                    out.push(Block::Para(inlines));
                    out.push(Block::Table(table));
                    continue;
                }
                out.push(Block::Para(inlines));
            }
            Mid::Caption(inlines, false) => {
                out.push(Block::Para(inlines));
            }
            Mid::Block(b) => out.push(b),
        }
    }
    out
}
