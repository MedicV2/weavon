use mlua::{Table, Value};
use weavon_ast::{
    Alignment, Attr, CitationMode, ColSpec, ColWidth, Format, ListAttributes, ListNumberDelim,
    ListNumberStyle, MathType, Meta, MetaValue, Pandoc, QuoteType, Text,
};
use weavon_core::shared::IntoText;

use super::{
    Cx, Peek, PeekError, all_choices, depth_message, haskell_type_name, is_none_or_nil,
    metatable_name, mismatch, optional, or_else, retrieving,
};
use crate::object::Node;
use crate::tree::{
    SCaption, SCaptionData, SCell, SCellData, SCitation, SMeta, SMetaValue, SPandoc, SRow,
    SRowData, STableBody, STableBodyData, STableFoot, STableHead,
};

impl Cx<'_> {
    pub(crate) fn attribute_list(&self, value: &Value) -> Peek<Vec<(Text, Text)>> {
        match value {
            Value::UserData(_) => match self.object("AttributeList", value)? {
                Node::AttributeList(pairs) => Ok(pairs.get().to_vec()),
                _ => Err(mismatch("AttributeList", value)),
            },
            Value::Table(table) if table.raw_len() == 0 => {
                self.key_value_pairs(value, |k| self.text(k), |v| self.text(v))
            }
            Value::Table(_) => self.list(value, |item| {
                self.pair(item, |k| self.text(k), |v| self.text(v))
            }),
            _ => Err(PeekError::failure("unsupported type")),
        }
    }

    fn attr_table(&self, value: &Value, table: &Table) -> Peek<Attr> {
        if table.raw_len() > 0 {
            let id = self.index(table, 1, |item| self.text(item))?;
            let classes =
                optional(self.index(table, 2, |item| self.list(item, |class| self.text(class))))?;
            let attributes = optional(self.index(table, 3, |item| self.attribute_list(item)))?;
            return Ok(Attr::new(
                id,
                classes.unwrap_or_default(),
                attributes.unwrap_or_default(),
            ));
        }
        let pairs = retrieving(
            "HTML-like attributes",
            self.key_value_pairs(value, |k| self.text(k), |v| self.text(v)),
        )?;
        let mut attr = Attr::default();
        if let Some((_, id)) = pairs.iter().find(|(key, _)| key == "id") {
            attr.id = id.clone();
        }
        if let Some((_, class)) = pairs.iter().find(|(key, _)| key == "class") {
            for class in class.split_whitespace() {
                self.charge(1, class.len())?;
                attr.classes.push(class.into_text());
            }
        }
        attr.attributes = pairs
            .into_iter()
            .filter(|(key, _)| key != "id" && key != "class")
            .collect();
        Ok(attr)
    }

    /// Reads an attribute set: an `Attr` object, a string (the identifier)
    /// or a table.
    pub(crate) fn attr(&self, value: &Value) -> Peek<Attr> {
        let read = || match value {
            Value::String(text) => Ok(Attr::new(self.lua_text(text)?, Vec::new(), Vec::new())),
            Value::UserData(_) => match self.object("Attr", value)? {
                Node::Attr(attr) => Ok(attr.get().clone()),
                _ => Err(mismatch("Attr", value)),
            },
            Value::Table(table) => self.attr_table(value, table),
            other => Err(PeekError::failure(weavon_ast::join_text!(
                "Cannot get Attr from ",
                haskell_type_name(other)
            ))),
        };
        retrieving("Attr", read())
    }

    /// Reads the argument of the constructor `pandoc.Attr`.
    pub(crate) fn attr_arguments(&self, id: &Value, classes: &Value, pairs: &Value) -> Peek<Attr> {
        match id {
            Value::String(text) => Ok(Attr::new(
                self.lua_text(text)?,
                optional(self.list(classes, |class| self.text(class)))?.unwrap_or_default(),
                optional(self.attribute_list(pairs))?.unwrap_or_default(),
            )),
            Value::Table(table) => self.attr_table(id, table).map_err(PeekError::thrown),
            Value::UserData(_) => {
                let attr = match self.object("Attr", id) {
                    Ok(Node::Attr(attr)) => Ok(attr.get().clone()),
                    Ok(_) => Err(mismatch("Attr", id)),
                    Err(error) => Err(error),
                };
                or_else(attr, || match self.object("AttributeList", id)? {
                    Node::AttributeList(pairs) => {
                        Ok(Attr::new("", Vec::new(), pairs.get().to_vec()))
                    }
                    _ => Err(mismatch("AttributeList", id)),
                })
                .map_err(PeekError::thrown)
            }
            other if is_none_or_nil(other) => Ok(Attr::default()),
            other => Err(PeekError::throw(weavon_ast::join_text!(
                "Cannot create Attr from ",
                haskell_type_name(other)
            ))),
        }
    }

    pub(crate) fn citation_mode(&self, value: &Value) -> Peek<CitationMode> {
        self.read(value, |name| {
            weavon_ast::match_name! { name,
                "AuthorInText" => Some(CitationMode::AuthorInText),
                "SuppressAuthor" => Some(CitationMode::SuppressAuthor),
                "NormalCitation" => Some(CitationMode::NormalCitation),
                _ => None,
            }
        })
    }

    pub(crate) fn math_type(&self, value: &Value) -> Peek<MathType> {
        self.read(value, |name| match name {
            "DisplayMath" => Some(MathType::DisplayMath),
            "InlineMath" => Some(MathType::InlineMath),
            _ => None,
        })
    }

    pub(crate) fn quote_type(&self, value: &Value) -> Peek<QuoteType> {
        self.read(value, |name| match name {
            "SingleQuote" => Some(QuoteType::SingleQuote),
            "DoubleQuote" => Some(QuoteType::DoubleQuote),
            _ => None,
        })
    }

    pub(crate) fn alignment(&self, value: &Value) -> Peek<Alignment> {
        self.read(value, |name| {
            weavon_ast::match_name! { name,
                "AlignLeft" => Some(Alignment::AlignLeft),
                "AlignRight" => Some(Alignment::AlignRight),
                "AlignCenter" => Some(Alignment::AlignCenter),
                "AlignDefault" => Some(Alignment::AlignDefault),
                _ => None,
            }
        })
    }

    pub(crate) fn number_style(&self, value: &Value) -> Peek<ListNumberStyle> {
        self.read(value, |name| {
            weavon_ast::match_name! { name,
                "DefaultStyle" => Some(ListNumberStyle::DefaultStyle),
                "Example" => Some(ListNumberStyle::Example),
                "Decimal" => Some(ListNumberStyle::Decimal),
                "LowerRoman" => Some(ListNumberStyle::LowerRoman),
                "UpperRoman" => Some(ListNumberStyle::UpperRoman),
                "LowerAlpha" => Some(ListNumberStyle::LowerAlpha),
                "UpperAlpha" => Some(ListNumberStyle::UpperAlpha),
                _ => None,
            }
        })
    }

    pub(crate) fn number_delim(&self, value: &Value) -> Peek<ListNumberDelim> {
        self.read(value, |name| {
            weavon_ast::match_name! { name,
                "DefaultDelim" => Some(ListNumberDelim::DefaultDelim),
                "Period" => Some(ListNumberDelim::Period),
                "OneParen" => Some(ListNumberDelim::OneParen),
                "TwoParens" => Some(ListNumberDelim::TwoParens),
                _ => None,
            }
        })
    }

    pub(crate) fn format(&self, value: &Value) -> Peek<Format> {
        self.text(value).map(Format)
    }

    /// Reads a shared `Citation` object.
    pub(crate) fn scitation(&self, value: &Value) -> Peek<SCitation> {
        match self.object("Citation", value)? {
            Node::Citation(citation) => Ok(citation),
            _ => Err(mismatch("Citation", value)),
        }
    }

    /// Reads list attributes: an object or a table of three items.
    pub(crate) fn list_attributes(&self, value: &Value) -> Peek<ListAttributes> {
        let object = match self.object("ListAttributes", value) {
            Ok(Node::ListAttributes(attributes)) => Ok(attributes),
            Ok(_) => Err(mismatch("ListAttributes", value)),
            Err(error) => Err(error),
        };
        let result = or_else(object, || {
            let table = self.raw_table(value)?;
            Ok(ListAttributes {
                start: self.integral(&crate::push::raw_get_index(table, 1)?)?,
                style: self.number_style(&crate::push::raw_get_index(table, 2)?)?,
                delim: self.number_delim(&crate::push::raw_get_index(table, 3)?)?,
            })
        });
        retrieving("ListAttributes", all_choices(result))
    }

    /// Reads a shared caption: an object, a table with the field `long`, or blocks.
    pub(crate) fn scaption_fuzzy(&self, value: &Value) -> Peek<SCaption> {
        let object = match self.object("Caption", value) {
            Ok(Node::Caption(caption)) => Ok(caption),
            Ok(_) => Err(mismatch("Caption", value)),
            Err(error) => Err(error),
        };
        let result = or_else(object, || {
            let short = optional(self.field(value, "short", |item| self.sinlines_fuzzy(item)))?;
            let long = self.field(value, "long", |item| self.sblocks_fuzzy(item))?;
            SCaption::new(self, SCaptionData { short, long })
        });
        let result = or_else(result, || {
            let long = self.sblocks_fuzzy(value)?;
            SCaption::new(self, SCaptionData { short: None, long })
        });
        let result = or_else(result, || {
            Err(mismatch(
                "Caption, list of Blocks, or compatible element",
                value,
            ))
        });
        retrieving("Caption", result)
    }

    /// Reads a shared table cell: an object or a table with the cell fields.
    pub(crate) fn scell_fuzzy(&self, value: &Value) -> Peek<SCell> {
        match value {
            Value::UserData(_) => match self.object("Cell", value)? {
                Node::Cell(cell) => Ok(cell),
                _ => Err(mismatch("Cell", value)),
            },
            Value::Table(_) => {
                self.charge(1, 0)?;
                let data = SCellData {
                    attr: self.field(value, "attr", |item| self.attr(item))?,
                    align: self.field(value, "alignment", |item| self.alignment(item))?,
                    row_span: self.field(value, "row_span", |item| self.integral(item))?,
                    col_span: self.field(value, "col_span", |item| self.integral(item))?,
                    content: self.field(value, "contents", |item| self.sblocks_fuzzy(item))?,
                };
                SCell::new(self, data)
            }
            _ => Err(mismatch("Cell or table", value)),
        }
    }

    /// Reads a shared table row: an object or a pair of attributes and cells.
    pub(crate) fn srow_fuzzy(&self, value: &Value) -> Peek<SRow> {
        match value {
            Value::UserData(_) => match self.object("Row", value)? {
                Node::Row(row) => Ok(row),
                _ => Err(mismatch("Row", value)),
            },
            Value::Table(_) => {
                self.charge(1, 0)?;
                let (attr, cells) = self.pair(
                    value,
                    |item| self.attr(item),
                    |item| self.list(item, |cell| self.scell_fuzzy(cell)),
                )?;
                SRow::new(self, SRowData { attr, cells })
            }
            _ => Err(mismatch("Row or table", value)),
        }
    }

    pub(crate) fn srows(&self, value: &Value) -> Peek<Vec<SRow>> {
        self.list(value, |item| self.srow_fuzzy(item))
    }

    /// Reads a shared `TableHead` object.
    pub(crate) fn stable_head(&self, value: &Value) -> Peek<STableHead> {
        match self.object("TableHead", value)? {
            Node::TableHead(head) => Ok(head),
            _ => Err(mismatch("TableHead", value)),
        }
    }

    /// Reads a shared `TableFoot` object.
    pub(crate) fn stable_foot(&self, value: &Value) -> Peek<STableFoot> {
        match self.object("TableFoot", value)? {
            Node::TableFoot(foot) => Ok(foot),
            _ => Err(mismatch("TableFoot", value)),
        }
    }

    /// Reads a shared table body: an object or a table with the body fields.
    pub(crate) fn stable_body_fuzzy(&self, value: &Value) -> Peek<STableBody> {
        let read = || match value {
            Value::UserData(_) => match self.object("TableBody", value)? {
                Node::TableBody(body) => Ok(body),
                _ => Err(mismatch("TableBody", value)),
            },
            Value::Table(_) => {
                let attr = self.field(value, "attr", |item| self.attr(item))?;
                let body = self.field(value, "body", |item| self.srows(item))?;
                let head = self.field(value, "head", |item| self.srows(item))?;
                let row_head_columns =
                    self.field(value, "row_head_columns", |item| self.integral(item))?;
                STableBody::new(
                    self,
                    STableBodyData {
                        attr,
                        row_head_columns,
                        head,
                        body,
                    },
                )
            }
            _ => Err(mismatch("Cell or table", value)),
        };
        retrieving("TableBody", read())
    }

    /// Reads the `bodies` argument of `pandoc.Table`: one table body, or
    /// else a list of table bodies. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> gives "all choices failed"
    /// when neither form converts.
    pub(crate) fn stable_bodies(&self, value: &Value) -> Peek<Vec<STableBody>> {
        let one = self.stable_body_fuzzy(value).map(|body| vec![body]);
        all_choices(or_else(one, || {
            self.list(value, |body| self.stable_body_fuzzy(body))
        }))
    }

    /// Reads a column specification: a pair of an alignment and a width.
    pub(crate) fn col_spec(&self, value: &Value) -> Peek<ColSpec> {
        let (align, width) = self.pair(
            value,
            |item| self.alignment(item),
            |item| {
                let width = retrieving("ColWidth", optional(self.real_float(item)))?;
                Ok(width.map_or(ColWidth::ColWidthDefault, ColWidth::ColWidth))
            },
        )?;
        Ok(ColSpec { align, width })
    }

    pub(crate) fn smeta_value(&self, value: &Value, depth: usize) -> Peek<SMetaValue> {
        let mut seen = Vec::new();
        self.smeta_value_seen(value, depth, &mut seen)
    }

    pub(crate) fn meta_value(&self, value: &Value, depth: usize) -> Peek<MetaValue> {
        self.smeta_value(value, depth).map(|value| value.to_ast())
    }

    fn smeta_value_seen(
        &self,
        value: &Value,
        depth: usize,
        seen: &mut Vec<usize>,
    ) -> Peek<SMetaValue> {
        if depth > self.max_depth {
            return Err(PeekError::throw(depth_message(self.max_depth)));
        }
        self.charge(1, 0)?;
        let mut read = || match value {
            Value::Boolean(flag) => Ok(SMetaValue::MetaBool(*flag)),
            Value::String(text) => self.lua_text(text).map(SMetaValue::MetaString),
            Value::Integer(number) => {
                let text = number.to_string();
                self.charge(1, text.len())?;
                Ok(SMetaValue::MetaString(text.into_text()))
            }
            Value::Number(number) => {
                let text = weavon_ast::json::show_double(*number);
                self.charge(1, text.len())?;
                Ok(SMetaValue::MetaString(text.into_text()))
            }
            Value::UserData(_) => or_else(
                self.sinline(value)
                    .map(|x| SMetaValue::MetaInlines(vec![x])),
                || self.sblock(value).map(|x| SMetaValue::MetaBlocks(vec![x])),
            ),
            Value::Table(table) => {
                let ptr = table.to_pointer() as usize;
                let mt = metatable_name(table);
                let is_list = matches!(mt.as_deref(), Some("Inlines" | "Blocks" | "List"))
                    || table.raw_len() > 0;
                if seen.contains(&ptr) {
                    let message = if is_list {
                        "stack overflow (retrieving a list)"
                    } else {
                        "stack overflow (retrieving key-value pairs)"
                    };
                    return Err(PeekError::throw(message.to_string()));
                }
                seen.push(ptr);
                let result = match mt.as_deref() {
                    Some("Inlines") => self.sinlines_fuzzy(value).map(SMetaValue::MetaInlines),
                    Some("Blocks") => self.sblocks_fuzzy(value).map(SMetaValue::MetaBlocks),
                    Some("List") => self
                        .list(value, |item| self.smeta_value_seen(item, depth + 1, seen))
                        .map(SMetaValue::MetaList),
                    _ if table.raw_len() == 0 => self
                        .map(value, |item| self.smeta_value_seen(item, depth + 1, seen))
                        .map(SMetaValue::MetaMap),
                    _ => {
                        let inlines = self
                            .list(value, |item| self.sinline(item))
                            .map(SMetaValue::MetaInlines);
                        let result = or_else(inlines, || {
                            self.list(value, |item| self.sblock(item))
                                .map(SMetaValue::MetaBlocks)
                        });
                        or_else(result, || {
                            self.list(value, |item| self.smeta_value_seen(item, depth + 1, seen))
                                .map(SMetaValue::MetaList)
                        })
                    }
                };
                seen.pop();
                result
            }
            _ => Err(PeekError::failure("could not get meta value")),
        };
        retrieving("MetaValue", read())
    }

    /// Reads shared metadata of a document: a table with string keys.
    pub(crate) fn smeta(&self, value: &Value) -> Peek<SMeta> {
        let _scope = self.begin_conversion();
        let mut seen = Vec::new();
        if let Value::Table(table) = value {
            seen.push(table.to_pointer() as usize);
        }
        retrieving(
            "Meta",
            self.map(value, |item| self.smeta_value_seen(item, 1, &mut seen)),
        )
        .map(SMeta)
    }

    /// Reads the metadata of a document as `weavon_ast::Meta`.
    pub(crate) fn meta(&self, value: &Value) -> Peek<Meta> {
        self.smeta(value).map(|meta| meta.to_ast())
    }

    /// Reads a shared `Pandoc` object (`O(1)` when unmodified).
    pub(crate) fn spandoc(&self, value: &Value) -> Peek<SPandoc> {
        let _scope = self.begin_conversion();
        let read = || match self.object("Pandoc", value)? {
            Node::Pandoc(doc) => Ok(doc),
            _ => Err(mismatch("Pandoc", value)),
        };
        retrieving("Pandoc", read())
    }

    /// Reads a `Pandoc` object as `weavon_ast::Pandoc`.
    pub(crate) fn pandoc(&self, value: &Value) -> Peek<Pandoc> {
        self.spandoc(value).map(|doc| doc.to_ast())
    }
}
