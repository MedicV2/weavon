use super::*;
use weavon_core::shared::text_from;

/// The kind of a list, for the separator between two adjacent lists.
#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum ListKind {
    Bullet,
    Ordered,
    Definition,
}

pub(super) fn list_kind(block: &Block) -> Option<ListKind> {
    match block {
        Block::BulletList(_) => Some(ListKind::Bullet),
        Block::OrderedList(..) => Some(ListKind::Ordered),
        Block::DefinitionList(_) => Some(ListKind::Definition),
        _ => None,
    }
}

/// Returns `true` when every list item is empty, starts with `Plain`, or
/// consists solely of a tight nested bullet/ordered list (iteratively, stack-safe).
fn is_tight_list(items: &[Vec<Block>]) -> bool {
    let mut stack: Vec<&[Block]> = items.iter().map(Vec::as_slice).collect();
    while let Some(item) = stack.pop() {
        match item {
            [] | [Block::Plain(_), ..] => {}
            [Block::BulletList(sub)] => stack.extend(sub.iter().map(Vec::as_slice)),
            [Block::OrderedList(b)] => stack.extend(b.1.iter().map(Vec::as_slice)),
            _ => return false,
        }
    }
    true
}

fn to_roman(mut number: i64) -> Text {
    const TABLE: &[(i64, &str)] = &[
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut out = Text::default();
    match number {
        0 => return Text::default(),
        1..4000 => {}
        _ => return text_from("?"),
    }
    for &(value, digits) in TABLE {
        while number >= value {
            out.push_str(digits);
            number -= value;
        }
    }
    out
}

/// A list that starts below 1 counts its letters from `a`.
fn alpha_number(start: i64, number: i64) -> i64 {
    if start < 1 {
        number.saturating_sub(start).saturating_add(1)
    } else {
        number
    }
}

fn to_alpha(number: i64) -> Text {
    if number < 1 {
        return text_from("a");
    }
    // Pandoc counts from `z` back to `a`: 27 is `a` again.
    let index = (number - 1) % 26;
    let mut buf = [0u8; 4];
    text_from(char::from(b'a' + u8::try_from(index).unwrap_or(0)).encode_utf8(&mut buf))
}

impl W<'_> {
    fn task_marker<'b>(
        &self,
        item: &'b [Block],
    ) -> Option<(&'static str, bool, &'b [Inline], bool)> {
        if !self.has(Extension::TaskLists) {
            return None;
        }
        let (inlines, para) = match item.first()? {
            Block::Plain(inlines) => (inlines, false),
            Block::Para(inlines) => (inlines, true),
            _ => return None,
        };
        let box_text = match inlines.first()? {
            Inline::Str(s) if s == "\u{2610}" || s == "\u{274F}" => {
                if self.plain() {
                    ""
                } else {
                    "[ ]"
                }
            }
            Inline::Str(s) if s == "\u{2612}" || s == "\u{2713}" => {
                if self.plain() {
                    ""
                } else {
                    "[x]"
                }
            }
            _ => return None,
        };
        let has_space = match inlines.get(1) {
            Some(Inline::Space) => true,
            None => false,
            Some(_) => return None,
        };
        Some((box_text, has_space, inlines.get(2..).unwrap_or(&[]), para))
    }

    fn list_item(&mut self, marker: &str, width: usize, item: &[Block]) -> Result<Doc> {
        self.list_level += 1;
        let result = self.list_item_contents(item);
        self.list_level -= 1;
        Ok(hang(width, literal(marker), result?))
    }

    fn list_item_contents(&mut self, item: &[Block]) -> Result<Doc> {
        let Some((task, has_space, tail, para)) = self.task_marker(item) else {
            return self.block_list(item);
        };
        let first = self.inline_list_with_breaks(tail, false, true)?;
        let blank = para
            || matches!(
                self.block_spacing(None, &item[0], item.get(1)),
                BlockSpacing::BlankAfterPlain
            );
        let end = if blank { blankline() } else { cr() };
        let rest = self.block_list(item.get(1..).unwrap_or(&[]))?;
        let sep = if has_space { space() } else { empty() };
        Ok(literal(task) + sep + first + end + rest)
    }

    fn join_items(&self, items: Vec<Doc>, tight: bool) -> Doc {
        if tight {
            vcat(items) + blankline()
        } else {
            let mut out = empty();
            for item in items {
                out += item + blankline();
            }
            out
        }
    }

    pub(super) fn bullet_list(&mut self, items: &[Vec<Block>]) -> Result<Doc> {
        let tight = is_tight_list(items);
        let mut docs = Vec::new();
        let width = if self.variant != Variant::Markua && self.has(Extension::FourSpaceRule) {
            crate::run_length(self.opts.tab_stop).max(2)
        } else {
            2
        };
        let bullet = if self.variant == Variant::Markua {
            '*'
        } else {
            '-'
        };
        let marker = format!("{bullet}{}", " ".repeat(width - 1));
        for item in items {
            docs.push(self.list_item(&marker, width, item)?);
        }
        Ok(self.join_items(docs, tight))
    }

    pub(super) fn ordered_list(
        &mut self,
        attrs: &ListAttributes,
        items: &[Vec<Block>],
    ) -> Result<Doc> {
        let tight = is_tight_list(items);
        let markua = self.variant == Variant::Markua;
        let fancy = markua || self.has(Extension::FancyLists);
        let start =
            if markua || self.has(Extension::Startnum) || self.variant == Variant::Commonmark {
                attrs.start
            } else {
                1
            };
        let mut docs = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let number = start.saturating_add(i64::try_from(index).unwrap_or(0));
            let marker = self.ordered_marker(attrs, start, number, fancy);
            let tab = crate::run_length(self.opts.tab_stop);
            let length = marker.chars().count();
            // A code block at the start of an item comes one space after the marker.
            let fence_first = matches!(item.first(), Some(Block::CodeBlock(..)));
            let pad = if markua || fence_first {
                1
            } else {
                tab.max(length + 1) - length
            };
            let full = format!("{marker}{}", " ".repeat(pad));
            let width = if !markua && self.has(Extension::FourSpaceRule) {
                tab
            } else {
                full.chars().count()
            };
            docs.push(self.list_item(&full, width, item)?);
        }
        Ok(self.join_items(docs, tight))
    }

    fn ordered_marker(
        &self,
        attrs: &ListAttributes,
        start: i64,
        number: i64,
        fancy: bool,
    ) -> String {
        if !fancy {
            let delim = match attrs.delim {
                ListNumberDelim::OneParen | ListNumberDelim::TwoParens
                    if self.variant == Variant::Commonmark =>
                {
                    ")"
                }
                _ => ".",
            };
            return weavon_ast::join_text!(number, delim);
        }
        let body: Text = match attrs.style {
            ListNumberStyle::DefaultStyle | ListNumberStyle::Decimal | ListNumberStyle::Example => {
                weavon_core::shared::text_owned(number.to_string())
            }
            ListNumberStyle::LowerRoman => to_roman(number),
            ListNumberStyle::UpperRoman => to_roman(number).to_uppercase(),
            ListNumberStyle::LowerAlpha => to_alpha(alpha_number(start, number)),
            ListNumberStyle::UpperAlpha => to_alpha(alpha_number(start, number)).to_uppercase(),
        };
        match attrs.delim {
            ListNumberDelim::OneParen => weavon_ast::join_text!(body, ")"),
            ListNumberDelim::TwoParens if self.variant == Variant::Markua => {
                weavon_ast::join_text!(body, ")")
            }
            ListNumberDelim::TwoParens => weavon_ast::join_text!("(", body, ")"),
            ListNumberDelim::Period | ListNumberDelim::DefaultDelim => {
                weavon_ast::join_text!(body, ".")
            }
        }
    }

    pub(super) fn definition_list(
        &mut self,
        items: &[(Vec<Inline>, Vec<Vec<Block>>)],
    ) -> Result<Doc> {
        self.list_level += 1;
        let result = self.definition_list_inner(items);
        self.list_level -= 1;
        result
    }

    fn definition_list_inner(&mut self, items: &[(Vec<Inline>, Vec<Vec<Block>>)]) -> Result<Doc> {
        let mut out = empty();
        let fallback = self.variant != Variant::Markua && !self.has(Extension::DefinitionLists);
        for (term, definitions) in items {
            let term_inlines = self.inlines(term)?;
            if fallback {
                let (lead, mid, _) = weavon_layout::split_edges(term_inlines);
                let term_doc = if mid.is_empty() {
                    empty()
                } else {
                    nowrap(lead + mid)
                };
                let mut defs = empty();
                for definition in definitions {
                    defs = defs.above_blank(self.definition_fallback_blocks(definition)?);
                }
                out += term_doc + literal("  ") + cr() + defs + blankline();
                continue;
            }
            let term_doc = nowrap(term_inlines);
            // The first definition sets the spacing of all definitions.
            let tight = definitions
                .first()
                .is_some_and(|d| matches!(d.first(), Some(Block::Plain(_))));
            let width = if self.variant != Variant::Markua && self.has(Extension::FourSpaceRule) {
                crate::run_length(self.opts.tab_stop).max(2)
            } else {
                2
            };
            let marker = if self.plain() {
                " ".repeat(width)
            } else {
                weavon_ast::join_text!(":", " ".repeat(width - 1))
            };
            let mut defs = if tight { empty() } else { blankline() };
            for (index, definition) in definitions.iter().enumerate() {
                if index > 0 {
                    defs += if tight { cr() } else { blankline() };
                }
                let contents = self.definition_blocks(definition)?;
                defs += hang(width, literal(marker.clone()), contents);
            }
            defs += blankline();
            out += term_doc + cr() + defs + blankline();
        }
        // Pandoc starts a definition list with a blank line, which shows at
        // the start of a quote, a list item or a note.
        Ok(if !fallback { blankline() + out } else { out })
    }

    /// Renders the blocks of one definition: Pandoc maps `block` directly
    /// without `block_list`'s list separators or raw-block newline padding.
    /// In `round_trip` mode (`weavon fmt`), `block_list` keeps blank-line
    /// separation between consecutive `Plain` blocks so the list round-trips.
    fn definition_blocks(&mut self, blocks: &[Block]) -> Result<Doc> {
        if self.round_trip {
            self.list_level += 1;
            let result = self.block_list(blocks);
            self.list_level -= 1;
            return result;
        }
        self.enter()?;
        let mut out = empty();
        for block in blocks {
            out += match block {
                Block::RawBlock(b) if self.variant != Variant::Commonmark => {
                    let (format, text) = &**b;
                    self.raw_block(block, &format.as_str().to_lowercase(), text, true)
                }
                _ => self.block(block)?,
            };
        }
        self.leave();
        Ok(out)
    }

    /// Renders the blocks of one fallback definition (`-definition_lists`),
    /// joining each block with a blank line while keeping `list_level` raised.
    fn definition_fallback_blocks(&mut self, blocks: &[Block]) -> Result<Doc> {
        self.enter()?;
        self.list_level += 1;
        let mut out = empty();
        let mut result = Ok(());
        for block in blocks {
            match self.block(block) {
                Ok(rendered) => out = out.above_blank(rendered),
                Err(error) => {
                    result = Err(error);
                    break;
                }
            }
        }
        self.list_level -= 1;
        self.leave();
        result.map(|()| out)
    }
}
