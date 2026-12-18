//! The constructors of the `pandoc` module, for example `pandoc.Str`.
//!
//! This is a port of the constructor functions of `pandoc-lua-marshal`
//! 0.3.2.1. The name of each parameter is part of the error text that a
//! script sees.

use mlua::Value;
use weavon_ast::{
    Attr, Cell, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, Pandoc, Target,
};

use crate::object::{Node, new_object};
use crate::peek::{Cx, LuaText, Peek, PeekError, all_choices, is_none_or_nil, none, retrieving};
use crate::push;
use crate::tree::{
    SAttr, SAttributeList, SBlock, SBlockKind, SCaption, SCaptionData, SCell, SCellData, SCitation,
    SCitationData, SInline, SInlineKind, SMeta, SMetaValue, SPandoc, SPandocData, SRow, SRowData,
    STable, STableBody, STableBodyData, STableFoot, STableHead, STableSectionData,
};

/// The arguments of one call of a function of the `pandoc` module.
pub(crate) struct Call<'a> {
    /// The conversion state.
    pub(crate) cx: &'a Cx<'a>,
    /// The function name, for error messages.
    pub(crate) name: &'a str,
    /// The arguments.
    pub(crate) arguments: &'a [Value],
}

impl Call<'_> {
    /// Returns argument `index` (from 0), or the "no value" marker.
    pub(crate) fn argument(&self, index: usize) -> Value {
        self.arguments.get(index).cloned().unwrap_or_else(none)
    }

    fn in_context<T>(&self, parameter: &str, result: Peek<T>) -> Peek<T> {
        match result {
            Ok(value) => Ok(value),
            Err(error) => Err(error.with_argument(parameter, self.name)),
        }
    }

    /// Reads a required argument.
    pub(crate) fn required<T>(
        &self,
        index: usize,
        parameter: &str,
        read: impl FnOnce(&Value) -> Peek<T>,
    ) -> Peek<T> {
        let missing = none();
        let value = self.arguments.get(index).unwrap_or(&missing);
        self.in_context(parameter, read(value))
    }

    /// Reads an optional argument: `nil` and a missing argument give `None`.
    pub(crate) fn optional<T>(
        &self,
        index: usize,
        parameter: &str,
        read: impl FnOnce(&Value) -> Peek<T>,
    ) -> Peek<Option<T>> {
        let Some(value) = self.arguments.get(index) else {
            return Ok(None);
        };
        if is_none_or_nil(value) {
            return Ok(None);
        }
        self.in_context(parameter, read(value)).map(Some)
    }

    #[inline(never)]
    pub(crate) fn sinlines(&self, index: usize, parameter: &str) -> Peek<Vec<SInline>> {
        self.required(index, parameter, |v| self.cx.sinlines_fuzzy(v))
    }

    #[inline(never)]
    pub(crate) fn opt_sinlines(&self, index: usize, parameter: &str) -> Peek<Option<Vec<SInline>>> {
        self.optional(index, parameter, |v| self.cx.sinlines_fuzzy(v))
    }

    #[inline(never)]
    pub(crate) fn inlines(&self, index: usize, parameter: &str) -> Peek<Vec<Inline>> {
        self.required(index, parameter, |v| self.cx.inlines_fuzzy(v))
    }

    #[inline(never)]
    pub(crate) fn sblocks(&self, index: usize, parameter: &str) -> Peek<Vec<SBlock>> {
        self.required(index, parameter, |v| self.cx.sblocks_fuzzy(v))
    }

    #[inline(never)]
    pub(crate) fn opt_sblocks(&self, index: usize, parameter: &str) -> Peek<Option<Vec<SBlock>>> {
        self.optional(index, parameter, |v| self.cx.sblocks_fuzzy(v))
    }

    #[inline(never)]
    pub(crate) fn spandoc(&self, index: usize, parameter: &str) -> Peek<SPandoc> {
        self.required(index, parameter, |v| self.cx.spandoc(v))
    }

    #[inline(never)]
    pub(crate) fn pandoc(&self, index: usize, parameter: &str) -> Peek<Pandoc> {
        self.required(index, parameter, |v| self.cx.pandoc(v))
    }

    #[inline(never)]
    pub(crate) fn text(&self, index: usize, parameter: &str) -> Peek<weavon_ast::Text> {
        self.required(index, parameter, |v| self.cx.text(v))
    }

    #[inline(never)]
    pub(crate) fn opt_text(&self, index: usize, parameter: &str) -> Peek<Option<weavon_ast::Text>> {
        self.optional(index, parameter, |v| self.cx.text(v))
    }

    #[inline(never)]
    pub(crate) fn integral(&self, index: usize, parameter: &str) -> Peek<i64> {
        self.required(index, parameter, |v| self.cx.integral(v))
    }

    #[inline(never)]
    pub(crate) fn opt_integral(&self, index: usize, parameter: &str) -> Peek<Option<i64>> {
        self.optional(index, parameter, |v| self.cx.integral(v))
    }

    #[inline(never)]
    fn attr(&self, index: usize) -> Peek<Attr> {
        Ok(self
            .optional(index, "attr", |v| self.cx.attr(v))?
            .unwrap_or_default())
    }

    #[inline(never)]
    fn srows(&self, index: usize, parameter: &str) -> Peek<Vec<SRow>> {
        Ok(self
            .optional(index, parameter, |v| self.cx.srows(v))?
            .unwrap_or_default())
    }
}

fn inline(call: &Call, kind: SInlineKind) -> Peek<Value> {
    let inline = SInline::new(call.cx, kind)?;
    Ok(new_object(call.cx.lua, Node::Inline(inline))?)
}

fn block(call: &Call, kind: SBlockKind) -> Peek<Value> {
    let block = SBlock::new(call.cx, kind)?;
    Ok(new_object(call.cx.lua, Node::Block(block))?)
}

fn object(call: &Call, node: Node) -> Peek<Value> {
    Ok(new_object(call.cx.lua, node)?)
}

/// Runs the constructor `call.name`.
pub(crate) fn construct(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let lua = cx.lua;
    weavon_ast::match_name! { call.name,
        "Cite" => {
            let content = call.sinlines(0, "content")?;
            let citations = call.required(1, "citations", |v| cx.list(v, |c| cx.scitation(c)))?;
            inline(call, SInlineKind::Cite(citations, content))
        },
        "Code" => {
            let text = call.text(0, "code")?;
            inline(call, SInlineKind::Code(call.attr(1)?, text))
        },
        "Emph" => inline(call, SInlineKind::Emph(call.sinlines(0, "content")?)),
        "Image" => build_image(call),
        "LineBreak" => inline(call, SInlineKind::LineBreak),
        "Link" => build_link(call),
        "Math" => {
            let math_type = call.required(0, "mathtype", |v| cx.math_type(v))?;
            inline(call, SInlineKind::Math(math_type, call.text(1, "text")?))
        },
        "Note" => inline(call, SInlineKind::Note(call.sblocks(0, "content")?)),
        "Quoted" => {
            let quote_type = call.required(0, "quotetype", |v| cx.quote_type(v))?;
            inline(
                call,
                SInlineKind::Quoted(quote_type, call.sinlines(1, "content")?),
            )
        },
        "RawInline" => {
            let format = call.required(0, "format", |v| cx.format(v))?;
            inline(call, SInlineKind::RawInline(format, call.text(1, "text")?))
        },
        "SmallCaps" => inline(call, SInlineKind::SmallCaps(call.sinlines(0, "content")?)),
        "SoftBreak" => inline(call, SInlineKind::SoftBreak),
        "Space" => inline(call, SInlineKind::Space),
        "Span" => {
            let content = call.sinlines(0, "content")?;
            inline(call, SInlineKind::Span(call.attr(1)?, content))
        },
        "Str" => inline(call, SInlineKind::Str(call.text(0, "text")?)),
        "Strikeout" => inline(call, SInlineKind::Strikeout(call.sinlines(0, "content")?)),
        "Strong" => inline(call, SInlineKind::Strong(call.sinlines(0, "content")?)),
        "Subscript" => inline(call, SInlineKind::Subscript(call.sinlines(0, "content")?)),
        "Superscript" => inline(call, SInlineKind::Superscript(call.sinlines(0, "content")?)),
        "Underline" => inline(call, SInlineKind::Underline(call.sinlines(0, "content")?)),
        "Inlines" => Ok(push::sinlines(
            lua,
            &call.sinlines(0, "inline_like_elements")?,
        )?),
        "BlockQuote" => block(call, SBlockKind::BlockQuote(call.sblocks(0, "content")?)),
        "BulletList" => {
            let items = call.required(0, "items", |v| cx.sitems_fuzzy(v))?;
            block(call, SBlockKind::BulletList(items))
        },
        "CodeBlock" => {
            let text = call.text(0, "text")?;
            block(call, SBlockKind::CodeBlock(call.attr(1)?, text))
        },
        "DefinitionList" => build_definition_list(call),
        "Div" => {
            let content = call.sblocks(0, "content")?;
            block(call, SBlockKind::Div(call.attr(1)?, content))
        },
        "Figure" => build_figure(call),
        "Header" => {
            let level = call.integral(0, "level")?;
            let content = call.sinlines(1, "content")?;
            block(call, SBlockKind::Header(level, call.attr(2)?, content))
        },
        "HorizontalRule" => block(call, SBlockKind::HorizontalRule),
        "LineBlock" => {
            let lines = call.required(0, "content", |v| cx.list(v, |l| cx.sinlines_fuzzy(l)))?;
            block(call, SBlockKind::LineBlock(lines))
        },
        "OrderedList" => {
            let items = call.required(0, "items", |v| cx.sitems_fuzzy(v))?;
            let attributes = call
                .optional(1, "listAttributes", |v| cx.list_attributes(v))?
                .unwrap_or_default();
            block(call, SBlockKind::OrderedList(attributes, items))
        },
        "Para" => block(call, SBlockKind::Para(call.sinlines(0, "content")?)),
        "Plain" => block(call, SBlockKind::Plain(call.sinlines(0, "content")?)),
        "RawBlock" => {
            let format = call.required(0, "format", |v| cx.format(v))?;
            block(call, SBlockKind::RawBlock(format, call.text(1, "text")?))
        },
        "Table" => build_table(call),
        "Blocks" => Ok(push::sblocks(
            lua,
            &call.sblocks(0, "block_like_elements")?,
        )?),
        "Attr" => {
            let attr =
                cx.attr_arguments(&call.argument(0), &call.argument(1), &call.argument(2))?;
            object(call, Node::Attr(SAttr::new(cx, attr)?))
        },
        "AttributeList" => {
            let pairs = call.required(0, "attribs", |v| cx.attribute_list(v))?;
            object(call, Node::AttributeList(SAttributeList::new(cx, pairs)?))
        },
        "Caption" => build_caption(call),
        "Cell" => build_cell(call),
        "Citation" => build_citation(call),
        "ListAttributes" => build_list_attributes(call),
        "Meta" => {
            let meta = call.required(0, "meta", |v| cx.smeta(v))?;
            Ok(push::smeta(lua, &meta)?)
        },
        "MetaBlocks" => {
            let content = call.sblocks(0, "content")?;
            Ok(push::smeta_value(lua, &SMetaValue::MetaBlocks(content))?)
        },
        "MetaBool" => {
            let argument = call.argument(0);
            let falsy = is_none_or_nil(&argument) || argument == Value::Boolean(false);
            Ok(Value::Boolean(!falsy))
        },
        "MetaInlines" => {
            let content = call.sinlines(0, "inlines")?;
            Ok(push::smeta_value(lua, &SMetaValue::MetaInlines(content))?)
        },
        "MetaList" => {
            let items =
                call.required(0, "values", |v| cx.list(v, |item| cx.smeta_value(item, 1)))?;
            Ok(push::smeta_value(lua, &SMetaValue::MetaList(items))?)
        },
        "MetaMap" => {
            let map = call.required(0, "key_value_map", |v| {
                // `cx.smeta` adds the context of the type `Meta`, which
                // the constructor `MetaMap` does not have.
                cx.smeta(v).map_err(PeekError::pop_context)
            })?;
            Ok(push::smeta_value(lua, &SMetaValue::MetaMap(map.0))?)
        },
        "MetaString" => Ok(push::text(lua, &call.text(0, "s")?)?),
        "Pandoc" => build_pandoc(call),
        "Row" => build_row(call),
        "TableBody" => build_table_body(call),
        "TableFoot" => build_table_foot(call),
        "TableHead" => build_table_head(call),
        other => Err(PeekError::throw(weavon_ast::join_text!(
            "pandoc.",
            other,
            " is not a constructor of Weavon"
        ))),
    }
}

fn build_image(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let caption = call.sinlines(0, "caption")?;
    let src = call.text(1, "src")?;
    let title = call
        .optional(2, "title", |v| cx.text(v))?
        .unwrap_or_default();
    let attr = call.attr(3)?;
    inline(
        call,
        SInlineKind::Image(attr, caption, Target::new(src, title)),
    )
}

fn build_link(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let content = call.sinlines(0, "content")?;
    let target = call.text(1, "target")?;
    let title = call
        .optional(2, "title", |v| cx.text(v))?
        .unwrap_or_default();
    let attr = call.attr(3)?;
    inline(
        call,
        SInlineKind::Link(attr, content, Target::new(target, title)),
    )
}

fn build_definition_list(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let items = call.required(0, "content", |v| {
        all_choices(match cx.list(v, |item| cx.sdefinition_item(item)) {
            Err(err) if err.is_failure() => cx.sdefinition_item(v).map(|item| vec![item]),
            other => other,
        })
    })?;
    block(call, SBlockKind::DefinitionList(items))
}

fn build_figure(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let content = call.sblocks(0, "content")?;
    let caption = match call.optional(1, "caption", |v| cx.scaption_fuzzy(v))? {
        Some(cap) => cap,
        None => SCaption::new(
            cx,
            SCaptionData {
                short: None,
                long: Vec::new(),
            },
        )?,
    };
    block(call, SBlockKind::Figure(call.attr(2)?, caption, content))
}

fn build_table(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let caption = call.required(0, "caption", |v| cx.scaption_fuzzy(v))?;
    let col_specs = call.required(1, "colspecs", |v| cx.list(v, |c| cx.col_spec(c)))?;
    let head = call.required(2, "head", |v| cx.stable_head(v))?;
    let bodies = call.required(3, "bodies", |v| cx.stable_bodies(v))?;
    let foot = call.required(4, "foot", |v| cx.stable_foot(v))?;
    let attr = call.attr(5)?;
    block(
        call,
        SBlockKind::Table(Box::new(STable {
            attr,
            caption,
            col_specs,
            head,
            bodies,
            foot,
        })),
    )
}

fn build_caption(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let long = call.opt_sblocks(0, "long")?;
    let short = call.opt_sinlines(1, "short")?;
    let cap = SCaption::new(
        cx,
        SCaptionData {
            short,
            long: long.unwrap_or_default(),
        },
    )?;
    object(call, Node::Caption(cap))
}

fn build_cell(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let content = call.sblocks(0, "blocks")?;
    let align = call.optional(1, "align", |v| cx.alignment(v))?;
    let row_span = call.opt_integral(2, "rowspan")?;
    let col_span = call.opt_integral(3, "colspan")?;
    let attr = call.attr(4)?;
    let default = Cell::default();
    let cell = SCell::new(
        cx,
        SCellData {
            attr,
            align: align.unwrap_or(default.align),
            row_span: row_span.unwrap_or(default.row_span),
            col_span: col_span.unwrap_or(default.col_span),
            content,
        },
    )?;
    object(call, Node::Cell(cell))
}

fn build_citation(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let id = call.text(0, "id")?;
    let mode = call.required(1, "mode", |v| cx.citation_mode(v))?;
    let prefix = call.opt_sinlines(2, "prefix")?;
    let suffix = call.opt_sinlines(3, "suffix")?;
    let note_num = call.opt_integral(4, "note_num")?;
    let hash = call.opt_integral(5, "hash")?;
    let cit = SCitation::new(
        cx,
        SCitationData {
            id,
            prefix: prefix.unwrap_or_default(),
            suffix: suffix.unwrap_or_default(),
            mode,
            note_num: note_num.unwrap_or(0),
            hash: hash.unwrap_or(0),
        },
    )?;
    object(call, Node::Citation(cit))
}

fn build_list_attributes(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let start = call.opt_integral(0, "start")?;
    let style = call.optional(1, "style", |v| cx.number_style(v))?;
    let delim = call.optional(2, "delimiter", |v| cx.number_delim(v))?;
    object(
        call,
        Node::ListAttributes(ListAttributes {
            start: start.unwrap_or(1),
            style: style.unwrap_or(ListNumberStyle::DefaultStyle),
            delim: delim.unwrap_or(ListNumberDelim::DefaultDelim),
        }),
    )
}

fn build_pandoc(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let blocks = call.sblocks(0, "blocks")?;
    let meta = call.optional(1, "meta", |v| cx.smeta(v))?;
    let doc = SPandoc::new(
        cx,
        SPandocData {
            meta: meta.unwrap_or_else(SMeta::default),
            blocks,
        },
    )?;
    object(call, Node::Pandoc(doc))
}

fn build_row(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let cells = call
        .optional(0, "cells", |v| cx.list(v, |cell| cx.scell_fuzzy(cell)))?
        .unwrap_or_default();
    let row = SRow::new(
        cx,
        SRowData {
            attr: call.attr(1)?,
            cells,
        },
    )?;
    object(call, Node::Row(row))
}

fn build_table_body(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let body = call.srows(0, "body")?;
    let head = call.srows(1, "head")?;
    let row_head_columns = call
        .optional(2, "row_head_columns", |v| cx.integral(v))?
        .unwrap_or(0);
    let table_body = STableBody::new(
        cx,
        STableBodyData {
            attr: call.attr(3)?,
            row_head_columns,
            head,
            body,
        },
    )?;
    object(call, Node::TableBody(table_body))
}

fn build_table_foot(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let rows = call.srows(0, "rows")?;
    let foot = STableFoot::new(
        cx,
        STableSectionData {
            attr: call.attr(1)?,
            rows,
        },
    )?;
    object(call, Node::TableFoot(foot))
}

fn build_table_head(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    let rows = call.srows(0, "rows")?;
    let head = STableHead::new(
        cx,
        STableSectionData {
            attr: call.attr(1)?,
            rows,
        },
    )?;
    object(call, Node::TableHead(head))
}

/// Reads the version specifier of `pandoc.types.Version`: a string of
/// numbers with periods between them, one number, or a list of numbers.
pub(crate) fn version(cx: &Cx, value: &Value) -> Peek<Vec<i64>> {
    let parse = |text: &str| -> Option<Vec<i64>> {
        if text.is_empty() {
            return None;
        }
        text.split('.')
            .map(|part| {
                let valid = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
                valid.then(|| part.parse::<i64>().ok()).flatten()
            })
            .collect()
    };
    let read = || match value {
        Value::String(text) => {
            let text = text.text();
            parse(&text).ok_or_else(|| {
                PeekError::failure(weavon_ast::join_text!("could not parse as Version: ", text))
            })
        }
        Value::Integer(number) => Ok(vec![*number]),
        Value::Number(_) => cx.integral(value).map(|number| vec![number]),
        Value::Table(_) => cx.list(value, |item| cx.integral(item)),
        Value::UserData(_) => match cx.object("Version", value)? {
            Node::Version(parts) => Ok(parts.get().to_vec()),
            _ => Err(crate::peek::mismatch("Version", value)),
        },
        _ => Err(crate::peek::mismatch("Version", value)),
    };
    retrieving("Version", read())
}
