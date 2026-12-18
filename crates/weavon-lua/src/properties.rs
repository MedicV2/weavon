//! The properties of each object type: the getter that converts one field
//! to Lua, and the setter that puts a Lua value into the field.
//!
//! This is a port of the property tables of `pandoc-lua-marshal` 0.3.2.1.

use mlua::{Lua, Value};
use weavon_ast::Target;

use crate::object::{Node, new_object};
use crate::peek::{Cx, Peek, PeekError, SDefinitionItem};
use crate::push;
use crate::tree::{
    SAttr, SAttributeList, SBlock, SBlockKind, SCaption, SCell, SCitation, SInline, SInlineKind,
    SPandoc, SRow, STable, STableBody, STableFoot, STableHead,
};

/// The content of an element, which has one of five forms.
enum Content {
    Blocks(Vec<SBlock>),
    Inlines(Vec<SInline>),
    Lines(Vec<Vec<SInline>>),
    DefItems(Vec<SDefinitionItem>),
    ListItems(Vec<Vec<SBlock>>),
}

// A content of the wrong form gives an empty list and no error. The Haskell
// original raises its error with `throwM` in the list monad, and `throwM`
// of a list is the empty list. So Pandoc never shows the text "expected
// Inlines, got ...", and Weavon does the same.
impl Content {
    fn inlines(self) -> Vec<SInline> {
        match self {
            Content::Inlines(inlines) => inlines,
            _ => Vec::new(),
        }
    }

    fn note_blocks(self) -> Vec<SBlock> {
        match self {
            Content::Blocks(blocks) => blocks,
            _ => Vec::new(),
        }
    }

    fn blocks(self, cx: &Cx) -> Peek<Vec<SBlock>> {
        match self {
            Content::Blocks(blocks) => Ok(blocks),
            Content::Inlines(inlines) if !inlines.is_empty() => {
                Ok(vec![SBlock::new(cx, SBlockKind::Plain(inlines))?])
            }
            _ => Ok(Vec::new()),
        }
    }

    fn lines(self) -> Vec<Vec<SInline>> {
        match self {
            Content::Lines(lines) => lines,
            _ => Vec::new(),
        }
    }

    fn def_items(self) -> Vec<SDefinitionItem> {
        match self {
            Content::DefItems(items) => items,
            _ => Vec::new(),
        }
    }

    fn list_items(self, cx: &Cx) -> Peek<Vec<Vec<SBlock>>> {
        match self {
            Content::Blocks(blocks) => Ok(blocks.into_iter().map(|block| vec![block]).collect()),
            Content::Lines(lines) => {
                let mut out = Vec::with_capacity(lines.len());
                for line in lines {
                    out.push(vec![SBlock::new(cx, SBlockKind::Plain(line))?]);
                }
                Ok(out)
            }
            Content::ListItems(items) => Ok(items),
            _ => Ok(Vec::new()),
        }
    }
}

/// Reads a value as the content of an element. The first form that
/// converts wins.
fn peek_content(cx: &Cx, value: &Value) -> Peek<Content> {
    let failed = |result: &Peek<Content>| matches!(result, Err(err) if err.is_failure());
    let mut result = cx.sinlines_fuzzy(value).map(Content::Inlines);
    if failed(&result) {
        result = cx
            .list(value, |item| cx.sinlines_fuzzy(item))
            .map(Content::Lines);
    }
    if failed(&result) {
        result = cx.sblocks_fuzzy(value).map(Content::Blocks);
    }
    if failed(&result) {
        result = cx
            .list(value, |item| cx.sblocks_fuzzy(item))
            .map(Content::ListItems);
    }
    if failed(&result) {
        result = cx
            .list(value, |item| cx.sdefinition_item(item))
            .map(Content::DefItems);
    }
    result
}

/// Returns the Lua value of a property of an object. The value is `nil`
/// when the object has no such property.
pub(crate) fn get_property(lua: &Lua, node: &Node, key: &str) -> mlua::Result<Value> {
    let absent = Ok(Value::Nil);
    match node {
        Node::Inline(inline) => match (key, inline.kind()) {
            ("tag", _) => push::text(lua, inline.tag()),
            ("attr", SInlineKind::Code(attr, _))
            | ("attr", SInlineKind::Image(attr, _, _) | SInlineKind::Link(attr, _, _))
            | ("attr", SInlineKind::Span(attr, _)) => push::attr(lua, attr),
            ("caption", SInlineKind::Image(_, caption, _)) => push::sinlines(lua, caption),
            ("citations", SInlineKind::Cite(citations, _)) => {
                push::list(lua, citations, push::scitation)
            }
            ("content", SInlineKind::Cite(_, content))
            | ("content", SInlineKind::Link(_, content, _))
            | ("content", SInlineKind::Span(_, content))
            | ("content", SInlineKind::Emph(content))
            | ("content", SInlineKind::Quoted(_, content))
            | ("content", SInlineKind::SmallCaps(content))
            | ("content", SInlineKind::Strikeout(content))
            | ("content", SInlineKind::Strong(content))
            | ("content", SInlineKind::Subscript(content))
            | ("content", SInlineKind::Superscript(content))
            | ("content", SInlineKind::Underline(content)) => push::sinlines(lua, content),
            ("content", SInlineKind::Note(content)) => push::sblocks(lua, content),
            ("format", SInlineKind::RawInline(format, _)) => push::text(lua, format.0.as_str()),
            ("mathtype", SInlineKind::Math(math_type, _)) => {
                push::text(lua, push::math_type_name(*math_type))
            }
            ("quotetype", SInlineKind::Quoted(quote_type, _)) => {
                push::text(lua, push::quote_type_name(*quote_type))
            }
            ("src", SInlineKind::Image(_, _, target)) => push::text(lua, &target.url),
            ("target", SInlineKind::Link(_, _, target)) => push::text(lua, &target.url),
            ("title", SInlineKind::Image(_, _, target) | SInlineKind::Link(_, _, target)) => {
                push::text(lua, &target.title)
            }
            ("text", SInlineKind::Code(_, text))
            | ("text", SInlineKind::RawInline(_, text))
            | ("text", SInlineKind::Math(_, text))
            | ("text", SInlineKind::Str(text)) => push::text(lua, text),
            _ => absent,
        },
        Node::Block(block) => match (key, block.kind()) {
            ("tag", _) => push::text(lua, block.tag()),
            ("attr", SBlockKind::CodeBlock(attr, _))
            | ("attr", SBlockKind::Div(attr, _))
            | ("attr", SBlockKind::Figure(attr, _, _))
            | ("attr", SBlockKind::Header(_, attr, _)) => push::attr(lua, attr),
            ("attr", SBlockKind::Table(table)) => push::attr(lua, &table.attr),
            ("bodies", SBlockKind::Table(table)) => {
                push::list(lua, &table.bodies, push::stable_body)
            }
            ("caption", SBlockKind::Figure(_, caption, _)) => push::scaption(lua, caption),
            ("caption", SBlockKind::Table(table)) => push::scaption(lua, &table.caption),
            ("colspecs", SBlockKind::Table(table)) => {
                push::list(lua, &table.col_specs, push::col_spec)
            }
            ("content", SBlockKind::Para(content))
            | ("content", SBlockKind::Plain(content))
            | ("content", SBlockKind::Header(_, _, content)) => push::sinlines(lua, content),
            ("content", SBlockKind::BlockQuote(content))
            | ("content", SBlockKind::Div(_, content))
            | ("content", SBlockKind::Figure(_, _, content)) => push::sblocks(lua, content),
            ("content", SBlockKind::LineBlock(lines)) => {
                push::list(lua, lines, |lua, line| push::sinlines(lua, line))
            }
            ("content", SBlockKind::BulletList(items))
            | ("content", SBlockKind::OrderedList(_, items)) => {
                push::list(lua, items, |lua, item| push::sblocks(lua, item))
            }
            ("content", SBlockKind::DefinitionList(items)) => {
                push::list(lua, items, push::sdefinition_item)
            }
            ("foot", SBlockKind::Table(table)) => push::stable_foot(lua, &table.foot),
            ("format", SBlockKind::RawBlock(format, _)) => push::text(lua, format.0.as_str()),
            ("head", SBlockKind::Table(table)) => push::stable_head(lua, &table.head),
            ("level", SBlockKind::Header(level, _, _)) => push::integer(lua, *level),
            ("listAttributes", SBlockKind::OrderedList(attrs, _)) => {
                push::list_attributes(lua, attrs)
            }
            ("text", SBlockKind::CodeBlock(_, text)) | ("text", SBlockKind::RawBlock(_, text)) => {
                push::text(lua, text)
            }
            _ => absent,
        },
        Node::Pandoc(doc) => match key {
            "blocks" => push::sblocks(lua, &doc.data().blocks),
            "meta" => push::smeta(lua, &doc.data().meta),
            _ => absent,
        },
        Node::Attr(attr) => {
            let attr = attr.get();
            weavon_ast::match_name! { key,
                "identifier" => push::text(lua, &attr.id),
                "classes" => push::list(lua, &attr.classes, |lua, class| push::text(lua, class)),
                "attributes" => new_object(
                    lua,
                    Node::AttributeList(SAttributeList::new_lua(lua, attr.attributes.clone())?),
                ),
                "tag" => push::text(lua, "Attr"),
                _ => absent,
            }
        }
        Node::Citation(citation) => {
            let citation = citation.data();
            weavon_ast::match_name! { key,
                "id" => push::text(lua, &citation.id),
                "mode" => push::text(lua, push::citation_mode_name(citation.mode)),
                "prefix" => push::sinlines(lua, &citation.prefix),
                "suffix" => push::sinlines(lua, &citation.suffix),
                "note_num" => push::integer(lua, citation.note_num),
                "hash" => push::integer(lua, citation.hash),
                _ => absent,
            }
        }
        Node::ListAttributes(attributes) => weavon_ast::match_name! { key,
            "start" => push::integer(lua, attributes.start),
            "style" => push::text(lua, push::number_style_name(attributes.style)),
            "delimiter" => push::text(lua, push::number_delim_name(attributes.delim)),
            _ => absent,
        },
        Node::Cell(cell) => {
            let cell = cell.data();
            weavon_ast::match_name! { key,
                "attr" => push::attr(lua, &cell.attr),
                "alignment" => push::text(lua, push::alignment_name(cell.align)),
                "row_span" => push::integer(lua, cell.row_span),
                "col_span" => push::integer(lua, cell.col_span),
                "contents" => push::sblocks(lua, &cell.content),
                _ => absent,
            }
        }
        Node::Row(row) => {
            let row = row.data();
            match key {
                "attr" => push::attr(lua, &row.attr),
                "cells" => push::list(lua, &row.cells, push::scell),
                _ => absent,
            }
        }
        Node::TableHead(head) => {
            let head = head.data();
            match key {
                "attr" => push::attr(lua, &head.attr),
                "rows" => push::list(lua, &head.rows, push::srow),
                _ => absent,
            }
        }
        Node::TableFoot(foot) => {
            let foot = foot.data();
            match key {
                "attr" => push::attr(lua, &foot.attr),
                "rows" => push::list(lua, &foot.rows, push::srow),
                _ => absent,
            }
        }
        Node::TableBody(body) => {
            let body = body.data();
            weavon_ast::match_name! { key,
                "attr" => push::attr(lua, &body.attr),
                "row_head_columns" => push::integer(lua, body.row_head_columns),
                "head" => push::list(lua, &body.head, push::srow),
                "body" => push::list(lua, &body.body, push::srow),
                _ => absent,
            }
        }
        Node::Caption(caption) => {
            let caption = caption.data();
            match key {
                "short" => match &caption.short {
                    Some(short) => push::sinlines(lua, short),
                    None => absent,
                },
                "long" => push::sblocks(lua, &caption.long),
                _ => absent,
            }
        }
        Node::AttributeList(_) | Node::Version(_) => absent,
    }
}

#[cold]
#[inline(never)]
fn unavailable_error(key: &str) -> PeekError {
    PeekError::throw(weavon_ast::join_text!(
        "Trying to set unavailable property ",
        key,
        "."
    ))
}

/// Makes the error for a property that the constructor of the object does
/// not have.
fn unavailable<T>(key: &str) -> Peek<T> {
    Err(unavailable_error(key))
}

/// Converts a failure of a property value to a Lua error, as `forcePeek`
/// does in the setter of a property.
fn force<T>(result: Peek<T>) -> Peek<T> {
    result.map_err(PeekError::thrown)
}

fn set_inline(cx: &Cx, inline: SInline, key: &str, value: &Value) -> Peek<SInline> {
    let kind = weavon_ast::match_name! { key,
        "attr" => {
            let attr = force(cx.attr(value))?;
            match inline.kind() {
                SInlineKind::Code(_, text) => SInlineKind::Code(attr, text.clone()),
                SInlineKind::Image(_, caption, target) => {
                    SInlineKind::Image(attr, caption.clone(), target.clone())
                }
                SInlineKind::Link(_, content, target) => {
                    SInlineKind::Link(attr, content.clone(), target.clone())
                }
                SInlineKind::Span(_, content) => SInlineKind::Span(attr, content.clone()),
                _ => return unavailable(key),
            }
        },
        "caption" => {
            let caption = force(cx.sinlines_fuzzy(value))?;
            match inline.kind() {
                SInlineKind::Image(attr, _, target) => {
                    SInlineKind::Image(attr.clone(), caption, target.clone())
                }
                _ => return unavailable(key),
            }
        },
        "citations" => {
            let citations = force(cx.list(value, |item| cx.scitation(item)))?;
            match inline.kind() {
                SInlineKind::Cite(_, content) => SInlineKind::Cite(citations, content.clone()),
                _ => return unavailable(key),
            }
        },
        "content" => {
            let content = force(peek_content(cx, value))?;
            match inline.kind() {
                SInlineKind::Cite(citations, _) => {
                    SInlineKind::Cite(citations.clone(), content.inlines())
                }
                SInlineKind::Emph(_) => SInlineKind::Emph(content.inlines()),
                SInlineKind::Link(attr, _, target) => {
                    SInlineKind::Link(attr.clone(), content.inlines(), target.clone())
                }
                SInlineKind::Quoted(quote_type, _) => {
                    SInlineKind::Quoted(*quote_type, content.inlines())
                }
                SInlineKind::SmallCaps(_) => SInlineKind::SmallCaps(content.inlines()),
                SInlineKind::Span(attr, _) => SInlineKind::Span(attr.clone(), content.inlines()),
                SInlineKind::Strikeout(_) => SInlineKind::Strikeout(content.inlines()),
                SInlineKind::Strong(_) => SInlineKind::Strong(content.inlines()),
                SInlineKind::Subscript(_) => SInlineKind::Subscript(content.inlines()),
                SInlineKind::Superscript(_) => SInlineKind::Superscript(content.inlines()),
                SInlineKind::Underline(_) => SInlineKind::Underline(content.inlines()),
                SInlineKind::Note(_) => SInlineKind::Note(content.note_blocks()),
                _ => return unavailable(key),
            }
        },
        "format" => {
            let format = force(cx.format(value))?;
            match inline.kind() {
                SInlineKind::RawInline(_, text) => SInlineKind::RawInline(format, text.clone()),
                _ => return unavailable(key),
            }
        },
        "mathtype" => {
            let math_type = force(cx.math_type(value))?;
            match inline.kind() {
                SInlineKind::Math(_, text) => SInlineKind::Math(math_type, text.clone()),
                _ => return unavailable(key),
            }
        },
        "quotetype" => {
            let quote_type = force(cx.quote_type(value))?;
            match inline.kind() {
                SInlineKind::Quoted(_, content) => SInlineKind::Quoted(quote_type, content.clone()),
                _ => return unavailable(key),
            }
        },
        "src" => {
            let url = force(cx.text(value))?;
            match inline.kind() {
                SInlineKind::Image(attr, caption, target) => SInlineKind::Image(
                    attr.clone(),
                    caption.clone(),
                    Target::new(url, target.title.clone()),
                ),
                _ => return unavailable(key),
            }
        },
        "target" => {
            let url = force(cx.text(value))?;
            match inline.kind() {
                SInlineKind::Link(attr, content, target) => SInlineKind::Link(
                    attr.clone(),
                    content.clone(),
                    Target::new(url, target.title.clone()),
                ),
                _ => return unavailable(key),
            }
        },
        "title" => {
            let title = force(cx.text(value))?;
            match inline.kind() {
                SInlineKind::Image(attr, caption, target) => SInlineKind::Image(
                    attr.clone(),
                    caption.clone(),
                    Target::new(target.url.clone(), title),
                ),
                SInlineKind::Link(attr, content, target) => SInlineKind::Link(
                    attr.clone(),
                    content.clone(),
                    Target::new(target.url.clone(), title),
                ),
                _ => return unavailable(key),
            }
        },
        "text" => {
            let text = force(cx.text(value))?;
            match inline.kind() {
                SInlineKind::Code(attr, _) => SInlineKind::Code(attr.clone(), text),
                SInlineKind::Math(math_type, _) => SInlineKind::Math(*math_type, text),
                SInlineKind::RawInline(format, _) => SInlineKind::RawInline(format.clone(), text),
                SInlineKind::Str(_) => SInlineKind::Str(text),
                _ => return unavailable(key),
            }
        },
        _ => return Ok(inline),
    };
    SInline::new(cx, kind)
}

/// Applies `change` to the table of a block. Each other block has no such
/// property.
fn set_table(cx: &Cx, block: &SBlock, key: &str, change: impl FnOnce(&mut STable)) -> Peek<SBlock> {
    match block.kind() {
        SBlockKind::Table(table) => {
            let mut updated = (**table).clone();
            change(&mut updated);
            SBlock::new(cx, SBlockKind::Table(Box::new(updated)))
        }
        _ => unavailable(key),
    }
}

fn set_block(cx: &Cx, block: SBlock, key: &str, value: &Value) -> Peek<SBlock> {
    let kind = weavon_ast::match_name! { key,
        "attr" => {
            let attr = force(cx.attr(value))?;
            match block.kind() {
                SBlockKind::CodeBlock(_, text) => SBlockKind::CodeBlock(attr, text.clone()),
                SBlockKind::Div(_, content) => SBlockKind::Div(attr, content.clone()),
                SBlockKind::Figure(_, caption, content) => {
                    SBlockKind::Figure(attr, caption.clone(), content.clone())
                }
                SBlockKind::Header(level, _, content) => {
                    SBlockKind::Header(*level, attr, content.clone())
                }
                _ => return set_table(cx, &block, key, |table| table.attr = attr),
            }
        },
        "bodies" => {
            let bodies = force(cx.list(value, |item| cx.stable_body_fuzzy(item)))?;
            return set_table(cx, &block, key, |table| table.bodies = bodies);
        },
        "caption" => {
            let caption = force(cx.scaption_fuzzy(value))?;
            match block.kind() {
                SBlockKind::Figure(attr, _, content) => {
                    SBlockKind::Figure(attr.clone(), caption, content.clone())
                }
                _ => return set_table(cx, &block, key, |table| table.caption = caption),
            }
        },
        "colspecs" => {
            let col_specs = force(cx.list(value, |item| cx.col_spec(item)))?;
            return set_table(cx, &block, key, |table| table.col_specs = col_specs);
        },
        "content" => {
            let content = force(peek_content(cx, value))?;
            match block.kind() {
                SBlockKind::Para(_) => SBlockKind::Para(content.inlines()),
                SBlockKind::Plain(_) => SBlockKind::Plain(content.inlines()),
                SBlockKind::Header(level, attr, _) => {
                    SBlockKind::Header(*level, attr.clone(), content.inlines())
                }
                SBlockKind::BlockQuote(_) => SBlockKind::BlockQuote(content.blocks(cx)?),
                SBlockKind::Div(attr, _) => SBlockKind::Div(attr.clone(), content.blocks(cx)?),
                SBlockKind::Figure(attr, caption, _) => {
                    SBlockKind::Figure(attr.clone(), caption.clone(), content.blocks(cx)?)
                }
                SBlockKind::LineBlock(_) => SBlockKind::LineBlock(content.lines()),
                SBlockKind::BulletList(_) => SBlockKind::BulletList(content.list_items(cx)?),
                SBlockKind::OrderedList(attributes, _) => {
                    SBlockKind::OrderedList(*attributes, content.list_items(cx)?)
                }
                SBlockKind::DefinitionList(_) => SBlockKind::DefinitionList(content.def_items()),
                _ => return unavailable(key),
            }
        },
        "foot" => {
            let foot = force(cx.stable_foot(value))?;
            return set_table(cx, &block, key, |table| table.foot = foot);
        },
        "format" => {
            let format = force(cx.format(value))?;
            match block.kind() {
                SBlockKind::RawBlock(_, text) => SBlockKind::RawBlock(format, text.clone()),
                _ => return unavailable(key),
            }
        },
        "head" => {
            let head = force(cx.stable_head(value))?;
            return set_table(cx, &block, key, |table| table.head = head);
        },
        "level" => {
            let level = force(cx.integral(value))?;
            match block.kind() {
                SBlockKind::Header(_, attr, content) => {
                    SBlockKind::Header(level, attr.clone(), content.clone())
                }
                _ => return unavailable(key),
            }
        },
        "listAttributes" => {
            let attributes = force(cx.list_attributes(value))?;
            match block.kind() {
                SBlockKind::OrderedList(_, items) => {
                    SBlockKind::OrderedList(attributes, items.clone())
                }
                _ => return unavailable(key),
            }
        },
        "text" => {
            let text = force(cx.text(value))?;
            match block.kind() {
                SBlockKind::CodeBlock(attr, _) => SBlockKind::CodeBlock(attr.clone(), text),
                SBlockKind::RawBlock(format, _) => SBlockKind::RawBlock(format.clone(), text),
                _ => return unavailable(key),
            }
        },
        _ => return Ok(block),
    };
    SBlock::new(cx, kind)
}

/// Puts a cached property value into the base of an object.
///
/// A key that is not a property that a script can write leaves the object
/// as it is. A value of the wrong form gives a Lua error.
pub(crate) fn set_property(cx: &Cx, node: Node, key: &str, value: &Value) -> Peek<Node> {
    match node {
        Node::Inline(inline) => set_inline(cx, inline, key, value).map(Node::Inline),
        Node::Block(block) => set_block(cx, block, key, value).map(Node::Block),
        Node::Pandoc(doc) => {
            let mut data = doc.data().clone();
            match key {
                "blocks" => data.blocks = force(cx.sblocks_fuzzy(value))?,
                "meta" => data.meta = force(cx.smeta(value))?,
                _ => return Ok(Node::Pandoc(doc)),
            }
            Ok(Node::Pandoc(SPandoc::new(cx, data)?))
        }
        Node::Attr(attr) => {
            let mut updated = attr.get().clone();
            weavon_ast::match_name! { key,
                "identifier" => updated.id = force(cx.text(value))?,
                "classes" => updated.classes = force(cx.list(value, |item| cx.text(item)))?,
                "attributes" => updated.attributes = force(cx.attribute_list(value))?,
                _ => return Ok(Node::Attr(attr)),
            }
            Ok(Node::Attr(SAttr::new(cx, updated)?))
        }
        Node::Citation(citation) => {
            let mut data = citation.data().clone();
            weavon_ast::match_name! { key,
                "id" => data.id = force(cx.text(value))?,
                "mode" => data.mode = force(cx.citation_mode(value))?,
                "prefix" => data.prefix = force(cx.sinlines_fuzzy(value))?,
                "suffix" => data.suffix = force(cx.sinlines_fuzzy(value))?,
                "note_num" => data.note_num = force(cx.integral(value))?,
                "hash" => data.hash = force(cx.integral(value))?,
                _ => return Ok(Node::Citation(citation)),
            }
            Ok(Node::Citation(SCitation::new(cx, data)?))
        }
        Node::ListAttributes(mut attributes) => {
            weavon_ast::match_name! { key,
                "start" => attributes.start = force(cx.integral(value))?,
                "style" => attributes.style = force(cx.number_style(value))?,
                "delimiter" => attributes.delim = force(cx.number_delim(value))?,
                _ => {}
            }
            Ok(Node::ListAttributes(attributes))
        }
        Node::Cell(cell) => {
            let mut data = cell.data().clone();
            weavon_ast::match_name! { key,
                "attr" => data.attr = force(cx.attr(value))?,
                "alignment" => data.align = force(cx.alignment(value))?,
                "row_span" => data.row_span = force(cx.integral(value))?,
                "col_span" => data.col_span = force(cx.integral(value))?,
                "contents" => data.content = force(cx.sblocks_fuzzy(value))?,
                _ => return Ok(Node::Cell(cell)),
            }
            Ok(Node::Cell(SCell::new(cx, data)?))
        }
        Node::Row(row) => {
            let mut data = row.data().clone();
            match key {
                "attr" => data.attr = force(cx.attr(value))?,
                "cells" => data.cells = force(cx.list(value, |item| cx.scell_fuzzy(item)))?,
                _ => return Ok(Node::Row(row)),
            }
            Ok(Node::Row(SRow::new(cx, data)?))
        }
        Node::TableHead(head) => {
            let mut data = head.data().clone();
            match key {
                "attr" => data.attr = force(cx.attr(value))?,
                "rows" => data.rows = force(cx.srows(value))?,
                _ => return Ok(Node::TableHead(head)),
            }
            Ok(Node::TableHead(STableHead::new(cx, data)?))
        }
        Node::TableFoot(foot) => {
            let mut data = foot.data().clone();
            match key {
                "attr" => data.attr = force(cx.attr(value))?,
                "rows" => data.rows = force(cx.srows(value))?,
                _ => return Ok(Node::TableFoot(foot)),
            }
            Ok(Node::TableFoot(STableFoot::new(cx, data)?))
        }
        Node::TableBody(body) => {
            let mut data = body.data().clone();
            weavon_ast::match_name! { key,
                "attr" => data.attr = force(cx.attr(value))?,
                "row_head_columns" => data.row_head_columns = force(cx.integral(value))?,
                "head" => data.head = force(cx.srows(value))?,
                "body" => data.body = force(cx.srows(value))?,
                _ => return Ok(Node::TableBody(body)),
            }
            Ok(Node::TableBody(STableBody::new(cx, data)?))
        }
        Node::Caption(caption) => {
            let mut data = caption.data().clone();
            match key {
                "short" => {
                    data.short = match value {
                        Value::Nil => None,
                        other => Some(force(cx.sinlines_fuzzy(other))?),
                    }
                }
                "long" => data.long = force(cx.sblocks_fuzzy(value))?,
                _ => return Ok(Node::Caption(caption)),
            }
            Ok(Node::Caption(SCaption::new(cx, data)?))
        }
        other @ (Node::AttributeList(_) | Node::Version(_)) => Ok(other),
    }
}
