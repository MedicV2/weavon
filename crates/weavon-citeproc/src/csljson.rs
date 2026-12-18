//! The format `csljson`: a reader and a writer of CSL JSON bibliographies.
//!
//! The reader gives a document with no blocks and two metadata fields:
//! `nocite` (a citation of `@*`) and `references` (one map for each item).
//! The writer gives the items of the `references` field as CSL JSON.
//!
//! The mapping between references and metadata is Pandoc code under the GPL.
//! These rules come from the oracle only (<!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->, `-f csljson` and
//! `-t csljson`). `docs/ISSUES.md` lists the forms that the oracle matrix
//! does not cover.

use std::collections::BTreeMap;
use std::sync::Arc;

use weavon_ast::{
    Attr, Block, Citation, CitationMode, Inline, MathType, Meta, MetaValue, Pandoc, QuoteType, Text,
};
use weavon_core::shared::{stringify_meta, text_from, text_owned};
use weavon_core::{
    Context, Error, FormatId, Reader, ReaderOptions, Result, Sources, Writer, WriterOptions,
};

use crate::haskell;
use crate::json::{self, DecodeError, Json};
use crate::markup::{self, Markup, Style};
use crate::reference::{self, Date, DateParts, JsonOut, Name, ReadError, Reference, Val, Variable};

/// Returns the reader when the format name is `csljson`.
pub fn reader(format: &str) -> Option<Reader> {
    (format == FormatId::Csljson).then(|| Reader::Text(Arc::new(read)))
}

/// Returns the writer when the format name is `csljson`.
pub fn writer(format: &str) -> Option<Writer> {
    (format == FormatId::Csljson).then(|| Writer::Text(Arc::new(write)))
}

const TOO_DEEP: &str = "the CSL JSON input is nested too deeply";

/// The largest depth of CSL JSON at each nesting limit (I-CITE-10).
const MAX_JSON_DEPTH: usize = 127;

fn read(sources: &Sources, _: &ReaderOptions, context: &mut Context) -> Result<Pandoc> {
    let max_depth = context.limits.max_nesting_depth;
    read_references(&sources.concat(), max_depth).map(references_to_document)
}

/// Reads a CSL JSON document without adding source padding.
pub fn read_document_unpadded(text: &str, max_depth: usize) -> Result<Pandoc> {
    read_bibliography(text, max_depth).map(references_to_document)
}

fn references_to_document(references: Vec<Reference<Vec<Markup>>>) -> Pandoc {
    let mut meta = Meta::default();
    meta.insert("nocite", nocite_all());
    meta.insert(
        "references",
        MetaValue::MetaList(references.iter().map(reference_to_meta).collect()),
    );
    Pandoc {
        meta,
        blocks: Vec::new(),
    }
}

/// Reads the references of a CSL JSON text: an array of items, or an object
/// with the array in the field `items`.
///
/// The error texts are the texts of the oracle (exit code 64).
pub fn read_references(text: &str, max_depth: usize) -> Result<Vec<Reference<Vec<Markup>>>> {
    references_of(text, max_depth, true)
}

/// Reads the references of a CSL JSON bibliography file. Unlike the reader
/// of the format, Pandoc parses the text of the file as it is.
pub fn read_bibliography(text: &str, max_depth: usize) -> Result<Vec<Reference<Vec<Markup>>>> {
    references_of(text, max_depth, false)
}

fn references_of(text: &str, max_depth: usize, pad: bool) -> Result<Vec<Reference<Vec<Markup>>>> {
    if weavon_ast::json::nesting_depth(text) > max_depth.min(MAX_JSON_DEPTH) {
        return Err(Error::Parse(text_from(TOO_DEEP)));
    }
    let root = if pad {
        parse_json(text)?
    } else {
        parse_json_text(text)?
    };
    let (items, under_items) = match &root {
        Json::Array(items) => (items.as_slice(), false),
        Json::Object(object) => match json::get(object, "items") {
            None => {
                return Err(Error::Parse(text_owned(
                    DecodeError::new("key \"items\" not found").to_string(),
                )));
            }
            Some(items) => (
                json::array(items)
                    .map_err(|error| Error::Parse(text_owned(error.at_key("items").to_string())))?,
                true,
            ),
        },
        _ => return Err(Error::Parse(text_from("expecting Object or Array"))),
    };
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let reference = reference::read_reference(item, max_depth).map_err(|error| {
            let error = error_at(error, index, under_items);
            match error {
                ReadError::Decode(error) => Error::Parse(text_owned(error.to_string())),
                ReadError::TooDeep => Error::Parse(text_from(TOO_DEEP)),
            }
        })?;
        out.push(reference);
    }
    Ok(out)
}

fn error_at(error: ReadError, index: usize, under_items: bool) -> ReadError {
    let error = error.at_index(index);
    if under_items {
        error.at_key("items")
    } else {
        error
    }
}

/// Parses JSON text. A syntax error has the text of `aeson`. Pandoc gives
/// the parser the text with a final newline and one more newline.
fn parse_json(text: &str) -> Result<Json> {
    let mut input = String::with_capacity(text.len() + 2);
    input.push_str(text);
    if !text.ends_with('\n') {
        input.push('\n');
    }
    input.push('\n');
    parse_json_text(&input)
}

fn parse_json_text(input: &str) -> Result<Json> {
    match weavon_ast::json::parse_value(input, MAX_JSON_DEPTH) {
        Ok(tape) => Ok(Json::from_value(tape.root())),
        Err(error) if error.is_too_deep() => Err(Error::Parse(text_from(TOO_DEEP))),
        Err(error) => Err(Error::Parse(text_owned(error.to_string()))),
    }
}

fn nocite_all() -> MetaValue {
    MetaValue::MetaInlines(vec![Inline::cite(
        vec![Citation {
            id: text_from("*"),
            prefix: Vec::new(),
            suffix: Vec::new(),
            mode: CitationMode::NormalCitation,
            note_num: 0,
            hash: 0,
        }],
        vec![Inline::Str(text_from("[@*]"))],
    )])
}

/// The metadata map of a reference, as the oracle gives it.
pub fn reference_to_meta(reference: &Reference<Vec<Markup>>) -> MetaValue {
    let mut map = BTreeMap::new();
    map.insert(
        text_from("id"),
        MetaValue::MetaString(text_from(&reference.id)),
    );
    map.insert(
        text_from("type"),
        MetaValue::MetaString(text_from(&reference.kind)),
    );
    for (variable, value) in &reference.variables {
        let value = match value {
            Val::Text(text) => MetaValue::MetaString(text_from(text)),
            Val::Fancy(markup) => MetaValue::MetaInlines(markup_to_inlines(markup)),
            Val::Num(number) => MetaValue::MetaString(text_owned(number.to_string())),
            Val::Names(names) => MetaValue::MetaList(names.iter().map(name_to_meta).collect()),
            Val::Date(date) => MetaValue::MetaString(text_owned(date_to_text(date))),
        };
        map.insert(text_from(variable.as_str()), value);
    }
    MetaValue::MetaMap(map)
}

fn name_to_meta(name: &Name) -> MetaValue {
    let mut map = BTreeMap::new();
    let parts = [
        ("family", &name.family),
        ("given", &name.given),
        ("dropping-particle", &name.dropping_particle),
        ("non-dropping-particle", &name.non_dropping_particle),
        ("suffix", &name.suffix),
        ("literal", &name.literal),
    ];
    for (key, value) in parts {
        if let Some(value) = value {
            map.insert(text_from(key), MetaValue::MetaString(text_from(value)));
        }
    }
    if name.comma_suffix {
        map.insert(text_from("comma-suffix"), MetaValue::MetaBool(true));
    }
    if name.static_ordering {
        map.insert(text_from("static-ordering"), MetaValue::MetaBool(true));
    }
    MetaValue::MetaMap(map)
}

/// The text form of a date in the metadata: EDTF dates joined by `/`, `~`
/// for an approximate date, or the literal.
fn date_to_text(date: &Date) -> String {
    let mut out = match &date.literal {
        Some(literal) => literal.clone(),
        None => date
            .parts
            .iter()
            .map(date_parts_to_text)
            .collect::<Vec<_>>()
            .join("/"),
    };
    if date.circa {
        out.push('~');
    }
    out
}

fn date_parts_to_text(parts: &DateParts) -> String {
    match parts.0.as_slice() {
        [] | [0] => String::new(),
        [year, rest @ ..] => {
            let mut out = year_to_text(*year);
            for part in rest.iter().take(2) {
                out.push_str(&weavon_data::concat2("-", &haskell_pad2(*part)));
            }
            out
        }
    }
}

fn year_to_text(year: i64) -> String {
    if year > 9999 {
        weavon_data::prefix_i64("y", year)
    } else if year < -10000 {
        weavon_data::prefix_i64("y", year + 1)
    } else if year < -1 {
        let mut out = String::from("-");
        weavon_data::push_u64_padded(&mut out, (-(year + 1)) as u64, 4);
        out
    } else {
        haskell_pad(year, 4)
    }
}

/// `printf "%0Nd"`: the sign counts in the width.
fn haskell_pad(value: i64, width: usize) -> String {
    weavon_data::prefix_i64_padded("", value, width)
}

fn haskell_pad2(value: i64) -> String {
    haskell_pad(value, 2)
}

/// An inline list with the joining rules of `Text.Pandoc.Builder`: adjacent
/// strings join, and adjacent spaces and breaks become one.
#[derive(Default)]
pub(crate) struct Inlines(pub(crate) Vec<Inline>);

impl Inlines {
    pub(crate) fn push(&mut self, inline: Inline) {
        let Some(last) = self.0.pop() else {
            self.0.push(inline);
            return;
        };
        use Inline::{
            Emph, LineBreak, SoftBreak, Space, Str, Strikeout, Strong, Subscript, Superscript,
            Underline,
        };
        let joined = match (last, inline) {
            (Space, Space) => Space,
            (Space | SoftBreak, SoftBreak) | (SoftBreak, Space) => SoftBreak,
            (Space | SoftBreak, LineBreak) | (LineBreak, Space | SoftBreak) => LineBreak,
            (Str(mut a), Str(b)) => {
                a.push_str(&b);
                Str(a)
            }
            (Emph(a), Emph(b)) => Emph(join(a, b)),
            (Underline(a), Underline(b)) => Underline(join(a, b)),
            (Strong(a), Strong(b)) => Strong(join(a, b)),
            (Subscript(a), Subscript(b)) => Subscript(join(a, b)),
            (Superscript(a), Superscript(b)) => Superscript(join(a, b)),
            (Strikeout(a), Strikeout(b)) => Strikeout(join(a, b)),
            (last, inline) => {
                self.0.push(last);
                inline
            }
        };
        self.0.push(joined);
    }

    pub(crate) fn extend(&mut self, inlines: Vec<Inline>) {
        let mut rest = inlines.into_iter();
        if let Some(first) = rest.next() {
            self.push(first);
        }
        self.0.extend(rest);
    }

    /// `B.text`: words become `Str`, white space becomes `Space` or `SoftBreak`.
    pub(crate) fn text(&mut self, text: &str) {
        let is_space = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r');
        let mut pieces = Vec::new();
        let mut rest = text;
        while let Some(first) = rest.chars().next() {
            let space = is_space(first);
            let end = rest
                .find(|c: char| is_space(c) != space)
                .unwrap_or(rest.len());
            let (piece, after) = rest.split_at(end);
            pieces.push(if !space {
                Inline::Str(weavon_core::shared::text_from(piece))
            } else if piece.contains(['\n', '\r']) {
                Inline::SoftBreak
            } else {
                Inline::Space
            });
            rest = after;
        }
        self.extend(pieces);
    }
}

/// The content of two joined elements: a plain concatenation, as in `Text.Pandoc.Builder`.
fn join(mut a: Vec<Inline>, b: Vec<Inline>) -> Vec<Inline> {
    a.extend(b);
    a
}

/// Inlines of markup, as the reader of the oracle gives them.
fn markup_to_inlines(markup: &[Markup]) -> Vec<Inline> {
    let mut out = Inlines::default();
    for part in markup {
        match part {
            Markup::Text(text) => {
                // `fromText`: `B.text` drops the leading and the trailing space.
                if text.starts_with(' ') {
                    out.push(Inline::Space);
                }
                out.text(text);
                if text.ends_with(' ') {
                    out.push(Inline::Space);
                }
            }
            Markup::Styled(style, parts) => {
                let inner = markup_to_inlines(parts);
                let span = |class: &str, inner| {
                    Inline::span(
                        weavon_ast::Attr::new(
                            "",
                            vec![weavon_core::shared::text_from(class)],
                            Vec::new(),
                        ),
                        inner,
                    )
                };
                match style {
                    Style::Quoted => out.push(Inline::Quoted(QuoteType::DoubleQuote, inner)),
                    Style::Italic => out.push(Inline::Emph(inner)),
                    Style::Bold => out.push(Inline::Strong(inner)),
                    Style::Underline => out.push(Inline::Underline(inner)),
                    Style::NoDecoration => out.push(span("nodecoration", inner)),
                    Style::SmallCaps => out.push(Inline::SmallCaps(inner)),
                    Style::Superscript => out.push(Inline::Superscript(inner)),
                    Style::Subscript => out.push(Inline::Subscript(inner)),
                    Style::NoCase => out.push(span("nocase", inner)),
                    Style::PlainSpan => out.push(Inline::span(Attr::default(), inner)),
                    Style::Normal | Style::Baseline => out.extend(inner),
                }
            }
            Markup::Div(class, parts) => out.push(Inline::span(
                weavon_ast::Attr::new(
                    "",
                    vec![weavon_core::shared::text_owned(weavon_data::concat2(
                        "csl-", class,
                    ))],
                    Vec::new(),
                ),
                markup_to_inlines(parts),
            )),
            Markup::Link(url, parts) => out.push(Inline::link(
                weavon_ast::Attr::default(),
                markup_to_inlines(parts),
                weavon_ast::Target::new(url.clone(), ""),
            )),
        }
    }
    out.0
}

fn write(doc: &Pandoc, _: &WriterOptions, context: &mut Context) -> Result<Text> {
    let max_depth = context.limits.max_nesting_depth;
    let items = match doc.meta.get("references") {
        Some(MetaValue::MetaList(items)) => items.as_slice(),
        _ => &[],
    };
    let mut out = Vec::new();
    for item in items {
        if let MetaValue::MetaMap(map) = item
            && let Some(reference) = meta_to_reference(map, max_depth)?
        {
            out.push(reference::reference_to_json(&reference, &|m: &Vec<
                Markup,
            >| {
                markup::render(m)
            }));
        }
    }
    // The reference ends the text with a line feed, also with `--standalone`
    // (row I-CLI-52).
    let mut text = reference::write_pretty(&JsonOut::Array(out));
    text.push('\n');
    Ok(weavon_core::shared::text_owned(text))
}

/// The key of a variable in the output: lower case, except the variables
/// that CSL writes in capitals.
fn output_key(key: &str) -> String {
    let lower = key.to_lowercase();
    weavon_ast::match_name! { lower.as_str(),
        "doi" | "isbn" | "issn" | "pmcid" | "pmid" | "url" => lower.to_uppercase(),
        _ => lower,
    }
}

fn too_deep() -> Error {
    Error::App(weavon_core::shared::text_from(
        "the references are nested too deeply",
    ))
}

/// A reference from its metadata map, or `None` when the map has no `id`
/// with a text value: the oracle drops such an entry.
pub(crate) fn meta_to_reference(
    map: &BTreeMap<Text, MetaValue>,
    max_depth: usize,
) -> Result<Option<Reference<Vec<Markup>>>> {
    let mut reference = Reference::default();
    let mut has_id = false;
    for (key, value) in map {
        let key = output_key(key);
        match key.as_str() {
            "id" => match meta_text(value) {
                Some(id) => {
                    reference.id = id;
                    has_id = true;
                }
                None => has_id = false,
            },
            "type" => reference.kind = meta_text(value).unwrap_or_default(),
            _ => {
                let value = match writer_kind(&key) {
                    WriterKind::Names => Val::Names(meta_to_names(value)),
                    WriterKind::Date => Val::Date(meta_to_date(value)),
                    WriterKind::Other => meta_to_val(value, max_depth)?,
                };
                reference.variables.insert(Variable::new(&key), value);
            }
        }
    }
    Ok(has_id.then_some(reference))
}

/// The text of a metadata value as the oracle reads a typed field: the
/// plain text of a string, inlines or blocks; the texts of a list joined by
/// a space; nothing for a Boolean, a map, or a list that holds one.
///
/// The walk uses a heap stack and one buffer because a list can nest deeper
/// than the thread stack permits.
fn meta_text(value: &MetaValue) -> Option<String> {
    let mut out = String::new();
    let mut stack = vec![Some(value)];
    while let Some(node) = stack.pop() {
        match node {
            None => out.push(' '),
            Some(
                value @ (MetaValue::MetaString(_)
                | MetaValue::MetaInlines(_)
                | MetaValue::MetaBlocks(_)),
            ) => out.push_str(&stringify_meta(value)),
            Some(MetaValue::MetaBool(_) | MetaValue::MetaMap(_)) => return None,
            Some(MetaValue::MetaList(items)) => {
                for (index, item) in items.iter().enumerate().rev() {
                    stack.push(Some(item));
                    if index > 0 {
                        stack.push(None);
                    }
                }
            }
        }
    }
    Some(out)
}

/// How the writer reads a metadata value.
enum WriterKind {
    Names,
    Date,
    Other,
}

/// The name and date variables of the writer. The oracle lists fewer
/// variables here than `variableType`: the names of CSL 1.0.1 and each date
/// except `available-date`.
fn writer_kind(key: &str) -> WriterKind {
    weavon_ast::match_name! { key,
        "author" | "collection-editor" | "composer" | "container-author" | "director"
        | "editor" | "editorial-director" | "illustrator" | "interviewer" | "original-author"
        | "recipient" | "reviewed-author" | "translator" => WriterKind::Names,
        "accessed" | "container" | "event-date" | "issued" | "original-date" | "submitted" => {
            WriterKind::Date
        },
        _ => WriterKind::Other,
    }
}

fn meta_to_val(value: &MetaValue, max_depth: usize) -> Result<Val<Vec<Markup>>> {
    Ok(match value {
        MetaValue::MetaString(text) => Val::Text(text.to_string()),
        MetaValue::MetaBool(value) => Val::Text(value.to_string()),
        MetaValue::MetaInlines(inlines) => Val::Fancy(inlines_to_markup(inlines, max_depth)?),
        MetaValue::MetaBlocks(blocks) => Val::Fancy(blocks_to_markup(blocks, max_depth)?),
        MetaValue::MetaList(_) | MetaValue::MetaMap(_) => Val::Text(String::new()),
    })
}

fn meta_to_names(value: &MetaValue) -> Vec<Name> {
    match value {
        MetaValue::MetaList(items) => items.iter().filter_map(meta_to_name).collect(),
        other => meta_to_name(other).into_iter().collect(),
    }
}

fn meta_to_name(value: &MetaValue) -> Option<Name> {
    match value {
        MetaValue::MetaBool(_) => None,
        MetaValue::MetaMap(map) => {
            let text = |key: &str| map.get(key).and_then(meta_text);
            let flag = |key: &str| map.get(key).is_some_and(is_true);
            Some(Name {
                family: text("family"),
                given: text("given"),
                dropping_particle: text("dropping-particle"),
                non_dropping_particle: text("non-dropping-particle"),
                suffix: text("suffix"),
                comma_suffix: flag("comma-suffix"),
                static_ordering: flag("static-ordering"),
                literal: text("literal"),
            })
        }
        other => Some(Name {
            literal: Some(meta_text(other)?),
            ..Name::default()
        }),
    }
}

fn is_true(value: &MetaValue) -> bool {
    match value {
        MetaValue::MetaBool(value) => *value,
        other => meta_text(other).is_some_and(|text| text == "true"),
    }
}

fn read_int(value: &MetaValue) -> Option<i64> {
    haskell::read_int(&meta_text(value)?)
}

/// The date parts of a `date-parts` list: each item that is a list gives one date.
fn meta_date_parts(dates: &[MetaValue]) -> Vec<DateParts> {
    dates
        .iter()
        .filter_map(|date| match date {
            MetaValue::MetaList(parts) => Some(list_date_parts(parts)),
            _ => None,
        })
        .collect()
}

fn list_date_parts(parts: &[MetaValue]) -> DateParts {
    DateParts(parts.iter().map(|p| read_int(p).unwrap_or(0)).collect())
}

/// The date of the `year`, `month` and `day` keys of a map, up to the first
/// missing part. With no month, the season gives the month: 20 plus the season.
fn map_date_parts(map: &BTreeMap<Text, MetaValue>) -> Option<DateParts> {
    let season = map.get("season").and_then(read_int);
    let month = map
        .get("month")
        .and_then(read_int)
        .or_else(|| season.map(|s| s.wrapping_add(20)));
    let parts: Vec<i64> = [
        map.get("year").and_then(read_int),
        month,
        map.get("day").and_then(read_int),
    ]
    .into_iter()
    .map_while(|part| part)
    .collect();
    (!parts.is_empty()).then_some(DateParts(parts))
}

fn meta_to_date(value: &MetaValue) -> Date {
    match value {
        MetaValue::MetaString(_) | MetaValue::MetaInlines(_) | MetaValue::MetaBlocks(_) => {
            reference::raw_date_edtf(&stringify_meta(value)).unwrap_or_default()
        }
        MetaValue::MetaMap(map) => {
            if let Some(raw) = map.get("raw").and_then(meta_text) {
                return reference::raw_date_edtf(&raw).unwrap_or_default();
            }
            let season = map.get("season").and_then(read_int);
            let parts = match map.get("date-parts") {
                Some(MetaValue::MetaList(dates)) => meta_date_parts(dates),
                Some(_) => Vec::new(),
                None => map_date_parts(map).into_iter().collect(),
            };
            Date {
                parts,
                circa: map.get("circa").is_some_and(is_true),
                season,
                literal: map.get("literal").and_then(meta_text),
            }
        }
        // The YAML form of `pandoc-citeproc`, a list of date maps with one date
        // for each map.
        MetaValue::MetaList(dates) => Date {
            parts: dates
                .iter()
                .filter_map(|date| match date {
                    MetaValue::MetaMap(map) => map_date_parts(map),
                    MetaValue::MetaList(parts) => Some(list_date_parts(parts)),
                    _ => None,
                })
                .collect(),
            ..Date::default()
        },
        MetaValue::MetaBool(_) => Date::default(),
    }
}

fn text(text: impl Into<String>) -> Markup {
    Markup::Text(text.into())
}

/// Markup of inlines, as the writer of the oracle makes it.
fn inlines_to_markup(inlines: &[Inline], depth: usize) -> Result<Vec<Markup>> {
    let mut out = Vec::new();
    for inline in inlines {
        let inner = |inlines: &[Inline]| -> Result<Vec<Markup>> {
            inlines_to_markup(inlines, depth.checked_sub(1).ok_or_else(too_deep)?)
        };
        let styled = |style, inlines: &[Inline]| -> Result<Markup> {
            Ok(Markup::Styled(style, inner(inlines)?))
        };
        match inline {
            Inline::Str(t) => out.push(text(t.clone())),
            Inline::Space | Inline::SoftBreak => out.push(text(" ")),
            Inline::LineBreak => out.push(text("\n")),
            Inline::Emph(i) => out.push(styled(Style::Italic, i)?),
            Inline::Strong(i) => out.push(styled(Style::Bold, i)?),
            Inline::Underline(i) => out.push(styled(Style::Underline, i)?),
            Inline::Superscript(i) => out.push(styled(Style::Superscript, i)?),
            Inline::Subscript(i) => out.push(styled(Style::Subscript, i)?),
            Inline::SmallCaps(i) => out.push(styled(Style::SmallCaps, i)?),
            Inline::Quoted(_, i) => out.push(styled(Style::Quoted, i)?),
            Inline::Strikeout(i) => {
                out.extend(inner(i)?);
            }
            Inline::Cite(b) => {
                let (_, i) = &**b;
                out.extend(inner(i)?);
            }
            Inline::Link(b) | Inline::Image(b) => {
                let (_, i, _) = &**b;
                out.extend(inner(i)?);
            }
            Inline::Code(b) => {
                let (_, code) = &**b;
                out.push(text(code.clone()))
            }
            Inline::Math(MathType::InlineMath, math) => {
                out.push(text(weavon_data::concat3("$", math, "$")))
            }
            Inline::Math(MathType::DisplayMath, math) => {
                out.push(text(weavon_data::concat3("$$", math, "$$")))
            }
            Inline::RawInline(..) | Inline::Note(_) => {}
            Inline::Span(b) => {
                let (attr, i) = &**b;
                match attr.classes.as_slice() {
                    [] if *attr == Attr::default() => out.push(styled(Style::PlainSpan, i)?),
                    [class] if class == "nocase" => out.push(styled(Style::NoCase, i)?),
                    [class] if class.starts_with("csl-") => {
                        out.push(Markup::Div(class.to_string(), inner(i)?));
                    }
                    _ => out.extend(inner(i)?),
                }
            }
        }
    }
    Ok(out)
}

/// Markup of blocks: the content of each block, with a newline between blocks.
fn blocks_to_markup(blocks: &[Block], depth: usize) -> Result<Vec<Markup>> {
    let mut out = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            out.push(text("\n"));
        }
        out.extend(block_to_markup(block, depth)?);
    }
    Ok(out)
}

fn block_to_markup(block: &Block, depth: usize) -> Result<Vec<Markup>> {
    let inner = depth.checked_sub(1).ok_or_else(too_deep)?;
    let items = |items: &[Vec<Block>]| -> Result<Vec<Markup>> {
        let mut out = Vec::new();
        for item in items {
            out.extend(blocks_to_markup(item, inner)?);
        }
        Ok(out)
    };
    Ok(match block {
        Block::Plain(i) | Block::Para(i) => inlines_to_markup(i, inner)?,
        Block::Header(b) => {
            let (_, _, i) = &**b;
            inlines_to_markup(i, inner)?
        }
        Block::LineBlock(lines) => {
            let mut out = Vec::new();
            for (index, line) in lines.iter().enumerate() {
                if index > 0 {
                    out.push(text("\n"));
                }
                out.extend(inlines_to_markup(line, inner)?);
            }
            out
        }
        Block::CodeBlock(b) => {
            let (_, code) = &**b;
            vec![text(code.clone())]
        }
        Block::BlockQuote(blocks) => blocks_to_markup(blocks, inner)?,
        Block::Div(b) => {
            let (_, blocks) = &**b;
            blocks_to_markup(blocks, inner)?
        }
        Block::Figure(b) => {
            let (_, _, blocks) = &**b;
            blocks_to_markup(blocks, inner)?
        }
        Block::BulletList(list) => items(list)?,
        Block::OrderedList(b) => {
            let (_, list) = &**b;
            items(list)?
        }
        Block::DefinitionList(entries) => {
            let mut out = Vec::new();
            for (term, definitions) in entries {
                out.extend(inlines_to_markup(term, inner)?);
                out.push(text(": "));
                out.extend(items(definitions)?);
            }
            out
        }
        Block::Table(table) => {
            let mut out = Vec::new();
            let mut first = true;
            let mut push_rows = |rows: &[weavon_ast::Row]| -> Result<()> {
                for row in rows {
                    if !first {
                        out.push(text("\n"));
                    }
                    first = false;
                    for cell in &row.cells {
                        out.extend(blocks_to_markup(&cell.content, inner)?);
                    }
                }
                Ok(())
            };
            push_rows(&table.head.rows)?;
            for body in &table.bodies {
                push_rows(&body.head)?;
                push_rows(&body.body)?;
            }
            push_rows(&table.foot.rows)?;
            out
        }
        Block::RawBlock(..) | Block::HorizontalRule => Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_text(text: &str) -> Result<Pandoc> {
        read(
            &Sources::from_text(text),
            &ReaderOptions::default(),
            &mut Context::pure(),
        )
    }

    fn error_text(text: &str) -> String {
        let error = read_text(text).unwrap_err();
        assert_eq!(error.exit_code(), 64);
        error.to_string()
    }

    fn round_trip(text: &str) -> String {
        let doc = read_text(text).unwrap();
        (write(&doc, &WriterOptions::default(), &mut Context::pure()).unwrap()).into_string()
    }

    #[test]
    fn unpadded_document_keeps_the_input_in_parse_errors() {
        let text = r#"[{"id":"a","title":"A"}]"#;
        assert_eq!(
            read_document_unpadded(text, 32).unwrap(),
            read_text(text).unwrap()
        );
        assert_eq!(
            read_document_unpadded("nope", 32).unwrap_err().to_string(),
            r#"Unexpected "nope", expecting JSON value"#
        );
    }

    #[test]
    fn errors_have_the_oracle_texts() {
        assert_eq!(
            error_text(""),
            "Unexpected end-of-input, expecting JSON value"
        );
        assert_eq!(
            error_text("nope"),
            "Unexpected \"nope\\n\\n\", expecting JSON value"
        );
        assert_eq!(
            error_text("{\"id\":\"x\"}"),
            "Error in $: key \"items\" not found"
        );
        assert_eq!(error_text("5"), "expecting Object or Array");
        assert_eq!(error_text("[{\"id\":\"a\"}] x"), "Trailing garbage");
        assert_eq!(
            error_text("{\"items\":[5]}"),
            "Error in $.items[0]: parsing Map failed, expected Object, but encountered Number"
        );
        assert_eq!(
            error_text("{\"items\":5}"),
            "Error in $.items: parsing [] failed, expected Array, but encountered Number"
        );
        assert_eq!(
            error_text(r#"[{"id":"a","issued":{"date-parts":[["x"]]},"volume":true}]"#),
            "Error in $[0]['date-parts'][0]: not a number"
        );
        assert_eq!(
            error_text(r#"[{"id":"a","author":[{"family":5}]}]"#),
            "Error in $[0][0].family: parsing Text failed, expected String, but encountered Number"
        );
        assert_eq!(
            error_text(r#"[{"id":"a","volume":3.5}]"#),
            "Error in $[0]: parsing Text failed, expected String, but encountered Number"
        );
    }

    #[test]
    fn the_depth_limit_counts_levels_exactly() {
        let nested = |levels: usize| format!("{}{}", "[".repeat(levels), "]".repeat(levels));
        let mut context = Context::pure();
        context.limits.max_nesting_depth = 5;
        let read = |text: String, context: &mut Context| {
            read(
                &Sources::from_text(text),
                &ReaderOptions::default(),
                context,
            )
            .unwrap_err()
            .to_string()
        };
        assert_eq!(read(nested(6), &mut context), TOO_DEEP);
        assert_ne!(read(nested(5), &mut context), TOO_DEEP);
    }

    #[test]
    fn dates_in_metadata_have_the_oracle_text() {
        let date = |parts: &[&[i64]]| Date {
            parts: parts.iter().map(|p| DateParts(p.to_vec())).collect(),
            ..Date::default()
        };
        assert_eq!(date_to_text(&date(&[&[-1]])), "-001");
        assert_eq!(date_to_text(&date(&[&[-2]])), "-0001");
        assert_eq!(date_to_text(&date(&[&[-10000]])), "-9999");
        assert_eq!(date_to_text(&date(&[&[-10001]])), "y-10000");
        assert_eq!(date_to_text(&date(&[&[10000]])), "y10000");
        assert_eq!(date_to_text(&date(&[&[0, 5]])), "0000-05");
        assert_eq!(date_to_text(&date(&[&[2001, -1]])), "2001--1");
        assert_eq!(date_to_text(&date(&[&[2001, 1, 123, 4]])), "2001-01-123");
        assert_eq!(date_to_text(&date(&[&[0], &[2001]])), "/2001");
        let circa = Date {
            circa: true,
            literal: Some("L".into()),
            ..date(&[&[2001]])
        };
        assert_eq!(date_to_text(&circa), "L~");
    }

    fn blocks_text(blocks: &[Block]) -> String {
        markup::render(&blocks_to_markup(blocks, 100).unwrap())
    }

    fn plain(text: &str) -> Block {
        Block::Plain(vec![Inline::Str(text.into())])
    }

    #[test]
    fn tables_definitions_and_spans_have_the_oracle_text() {
        use weavon_ast::{Attr, Caption, Cell, Row, Table, TableBody, TableFoot, TableHead};
        let row = |a: &str, b: &str| Row {
            attr: Attr::default(),
            cells: [a, b]
                .iter()
                .map(|t| Cell {
                    content: vec![plain(t)],
                    ..Cell::default()
                })
                .collect(),
        };
        let table = Block::Table(Box::new(Table {
            attr: Attr::default(),
            caption: Caption {
                short: None,
                long: vec![plain("cap")],
            },
            col_specs: Vec::new(),
            head: TableHead {
                attr: Attr::default(),
                rows: vec![row("h1", "h2")],
            },
            bodies: vec![TableBody {
                attr: Attr::default(),
                row_head_columns: 0,
                head: vec![row("i1", "i2")],
                body: vec![row("r1", "r2")],
            }],
            foot: TableFoot {
                attr: Attr::default(),
                rows: vec![row("f1", "f2")],
            },
        }));
        assert_eq!(
            blocks_text(&[plain("a"), table, plain("b")]),
            "a\nh1h2\ni1i2\nr1r2\nf1f2\nb"
        );
        let definitions = Block::DefinitionList(vec![
            (vec![Inline::Str("T".into())], vec![vec![plain("D")]]),
            (Vec::new(), Vec::new()),
        ]);
        assert_eq!(blocks_text(&[definitions]), "T: D: ");
        let span = |id: &str, classes: &[&str]| {
            let attr = Attr {
                id: id.into(),
                classes: classes.iter().map(|c| (*c).into()).collect(),
                attributes: Vec::new(),
            };
            markup::render(
                &inlines_to_markup(&[Inline::span(attr, vec![Inline::Str("x".into())])], 100)
                    .unwrap(),
            )
        };
        assert_eq!(span("", &["csl-a", "x"]), "x");
        assert_eq!(span("", &["x", "csl-a"]), "x");
        assert_eq!(span("i", &["csl-a"]), "<div class=\"csl-csl-a\">x</div>");
    }

    /// The YAML date list of `pandoc-citeproc`.
    /// Expected `date-parts` match the oracle for the same YAML.
    #[test]
    fn a_list_of_date_maps_gives_one_date_for_each_map() {
        use MetaValue::{MetaBool, MetaList, MetaMap, MetaString};
        let text = |t: &str| MetaString(t.into());
        let map = |pairs: &[(&str, MetaValue)]| {
            MetaMap(
                pairs
                    .iter()
                    .map(|(k, v)| (weavon_ast::Text::new(k), v.clone()))
                    .collect(),
            )
        };
        let parts = |value: MetaValue| -> Vec<Vec<i64>> {
            meta_to_date(&value)
                .parts
                .into_iter()
                .map(|p| p.0)
                .collect()
        };
        let year = |y: &str| map(&[("year", text(y))]);
        assert_eq!(
            parts(MetaList(vec![map(&[
                ("year", text("2012")),
                ("month", text("3"))
            ])])),
            [[2012, 3]]
        );
        assert_eq!(
            parts(MetaList(vec![map(&[
                ("year", text("2012")),
                ("month", text("3")),
                ("day", text("4"))
            ])])),
            [[2012, 3, 4]]
        );
        assert_eq!(
            parts(MetaList(vec![year("2001"), year("2003")])),
            [[2001], [2003]]
        );
        assert_eq!(
            parts(MetaList(vec![map(&[
                ("year", text("2012")),
                ("season", text("2"))
            ])])),
            [[2012, 22]]
        );
        assert_eq!(
            parts(MetaList(vec![map(&[
                ("year", text("2012")),
                ("circa", MetaBool(true))
            ])])),
            [[2012]]
        );
        assert_eq!(
            parts(MetaList(vec![map(&[
                ("year", text("2012")),
                ("month", text("03"))
            ])])),
            [[2012, 3]]
        );
        assert_eq!(parts(MetaList(vec![year("2012"), text("2013")])), [[2012]]);
        assert!(parts(MetaList(vec![map(&[("literal", text("spring"))])])).is_empty());
        assert_eq!(
            parts(MetaList(vec![
                MetaList(vec![text("2001"), text("2")]),
                year("2003")
            ])),
            [vec![2001, 2], vec![2003]]
        );
    }

    #[test]
    fn the_writer_gives_the_oracle_bytes() {
        assert_eq!(round_trip("[]"), "[]\n");
        assert_eq!(
            round_trip(r#"[{"id":1,"volume":3,"title":"a <sc>b</sc>"}]"#),
            "[\n  {\n    \"id\": \"1\",\n    \"title\": \"a <span style=\\\"font-variant:small-caps;\\\">b</span>\",\n    \"type\": \"\",\n    \"volume\": \"3\"\n  }\n]\n"
        );
    }
}
