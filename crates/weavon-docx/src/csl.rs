//! Live citation fields of Zotero and Mendeley.
//!
//! Zotero writes each citation as a Word field with the instruction
//! `ADDIN ZOTERO_ITEM CSL_CITATION {…}`. Mendeley writes
//! `ADDIN CSL_CITATION {…}`. The JSON object has a `citationItems` array.
//! Each item has an `id`, and can have `prefix`, `suffix`, `locator`,
//! `label`, `suppress-author`, `author-only`, `uris` (the Zotero library
//! URIs of the reference) and `itemData` (a CSL JSON reference).
//!
//! The reader uses [`parse`]. The writer uses [`encode`].

use std::collections::HashMap;
use std::fmt::Write;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

use weavon_ast::json::{JsonKind, JsonValue, JsonWriter, parse_value, parse_value_prefix};
use weavon_ast::{Citation, CitationMode, Meta, MetaValue, Pandoc, Text};
use weavon_core::{Context, Writer, WriterOptions};

/// The largest field instruction, in bytes, that native mode reads as a
/// citation. A larger field keeps only its visible result text.
pub(crate) const MAX_INSTRUCTION_BYTES: usize = 4 << 20;

/// The start of the URI that the writer gives a reference with no Zotero
/// URI. Zotero then uses the `itemData` of the item.
pub(crate) const LOCAL_URI: &str = "http://zotero.org/users/local/weavon/items/";

/// The URL of the CSL citation schema that Zotero writes.
const SCHEMA: &str =
    "https://github.com/citation-style-language/schema/raw/master/csl-citation.json";

/// The rules that the reader applies to a citation field.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rules {
    /// The rules of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. The keywords are case-sensitive. A value
    /// of the wrong JSON type makes the field plain text.
    Pandoc,
    /// The rules of native mode. The keywords are not case-sensitive, a
    /// Boolean can be the number 0 or 1, and an item with no `id` takes the
    /// `id` of its `itemData`.
    Native,
}

/// One item of a citation field.
#[derive(Debug, PartialEq)]
pub(crate) struct Item {
    pub(crate) id: Text,
    pub(crate) prefix: Option<String>,
    pub(crate) suffix: Option<String>,
    pub(crate) locator: Option<String>,
    pub(crate) label: Option<String>,
    pub(crate) mode: CitationMode,
    /// The `itemData` object as compact JSON.
    pub(crate) item_data: Option<String>,
    /// The strings of the `uris` array. Native mode only.
    pub(crate) uris: Vec<String>,
}

/// Returns the JSON text of a citation field instruction, or `None` when
/// the instruction is not a Zotero or Mendeley citation.
pub(crate) fn payload(instruction: &str, rules: Rules) -> Option<&str> {
    let rest = keyword(instruction.trim_start(), "ADDIN", rules)?;
    let rest = rest.trim_start();
    let rest = keyword(rest, "ZOTERO_ITEM", rules).map_or(rest, str::trim_start);
    let rest = keyword_prefix(rest, "CSL_CITATION", rules)?;
    Some(rest.trim_start())
}

/// Strips `word` and the white space after it from the start of `text`.
fn keyword<'a>(text: &'a str, word: &str, rules: Rules) -> Option<&'a str> {
    let rest = keyword_prefix(text, word, rules)?;
    rest.starts_with(char::is_whitespace).then_some(rest)
}

/// Strips `word` from the start of `text`.
fn keyword_prefix<'a>(text: &'a str, word: &str, rules: Rules) -> Option<&'a str> {
    let head = text.get(..word.len())?;
    let same = match rules {
        Rules::Pandoc => head == word,
        Rules::Native => head.eq_ignore_ascii_case(word),
    };
    same.then(|| text.at(word.len()..))
}

/// Parses the items of a citation field instruction. Returns `None` when
/// the instruction is not a citation, when the JSON is not valid, when the
/// rules reject a value, or, in native mode, when no item has an `id`. The
/// caller then keeps the visible text.
pub(crate) fn parse(instruction: &str, max_depth: usize, rules: Rules) -> Option<Vec<Item>> {
    let json = payload(instruction, rules)?;
    let tape = match rules {
        Rules::Pandoc => parse_value(json, max_depth).ok()?,
        Rules::Native => {
            if json.len() > MAX_INSTRUCTION_BYTES {
                return None;
            }
            parse_value_prefix(json, max_depth).ok()?.0
        }
    };
    let root = tape.root();
    let items = match root.kind() {
        JsonKind::Array => root,
        JsonKind::Object => {
            match root.lookup("citationID").map(|id| id.kind()) {
                None | Some(JsonKind::Null | JsonKind::String(_)) => {}
                Some(_) if rules == Rules::Native => {}
                Some(_) => return None,
            }
            root.lookup("citationItems").filter(JsonValue::is_array)?
        }
        _ => return None,
    };
    let mut out = Vec::with_capacity(items.len());
    for value in items.items() {
        match item(value, max_depth, rules) {
            Some(item) if rules == Rules::Native && item.id.is_empty() => {}
            Some(item) => out.push(item),
            None if rules == Rules::Native => {}
            None => return None,
        }
    }
    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> gives a `Cite` with no citations for an empty list.
    // Native mode keeps the field text.
    (rules == Rules::Pandoc || !out.is_empty()).then_some(out)
}

/// Parses one item of `citationItems`.
fn item(value: JsonValue<'_>, max_depth: usize, rules: Rules) -> Option<Item> {
    if !value.is_object() {
        return None;
    }
    let item_data = match value.lookup("itemData") {
        None => None,
        Some(data) if matches!(data.kind(), JsonKind::Null) => None,
        Some(data) if data.is_object() => {
            let json = data.to_compact_json();
            if rules == Rules::Pandoc
                && weavon_citeproc::csljson::read_references(
                    &weavon_ast::join_text!("[", json, "]"),
                    max_depth,
                )
                .is_err()
            {
                return None;
            }
            Some(json)
        }
        Some(_) if rules == Rules::Native => None,
        Some(_) => return None,
    };
    let id = match value.lookup("id").map(|id| id.kind()) {
        Some(JsonKind::String(text)) => text_from(text),
        Some(JsonKind::Number(number)) => number_text(number, rules)?,
        _ if rules == Rules::Native => item_data
            .as_deref()
            .and_then(|json| {
                let tape = parse_value(json, max_depth).ok()?;
                let id = tape.root().lookup("id")?;
                match id.kind() {
                    JsonKind::String(text) => Some(text_from(text)),
                    JsonKind::Number(number) => number_text(number, rules),
                    _ => None,
                }
            })
            .unwrap_or_default(),
        _ => return None,
    };
    let suppress = flag(value.lookup("suppress-author"), rules)?;
    let author_only = flag(value.lookup("author-only"), rules)?;
    let mode = if suppress {
        CitationMode::SuppressAuthor
    } else if author_only {
        CitationMode::AuthorInText
    } else {
        CitationMode::NormalCitation
    };
    let locator = value
        .lookup("locator")
        .and_then(|locator| match locator.kind() {
            JsonKind::String(text) => Some(text.to_owned()),
            JsonKind::Number(number) => number_text(number, rules).map(Text::into_string),
            _ => None,
        });
    Some(Item {
        id,
        prefix: string(value.lookup("prefix"), rules)?,
        suffix: string(value.lookup("suffix"), rules)?,
        locator,
        label: string(value.lookup("label"), rules)?,
        mode,
        item_data,
        uris: uris(value.lookup("uris"), rules),
    })
}

/// Reads the strings of a `uris` array. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does not read it.
fn uris(value: Option<JsonValue<'_>>, rules: Rules) -> Vec<String> {
    match value {
        Some(array) if rules == Rules::Native && array.is_array() => array
            .items()
            .filter_map(|uri| uri.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

/// Reads an optional string. The outer `None` rejects the field.
fn string(value: Option<JsonValue<'_>>, rules: Rules) -> Option<Option<String>> {
    match value.map(|value| value.kind()) {
        None | Some(JsonKind::Null) => Some(None),
        Some(JsonKind::String(text)) => Some(Some(text.to_owned())),
        Some(_) if rules == Rules::Native => Some(None),
        Some(_) => None,
    }
}

/// Reads an optional Boolean. The outer `None` rejects the field.
fn flag(value: Option<JsonValue<'_>>, rules: Rules) -> Option<bool> {
    match value.map(|value| value.kind()) {
        None | Some(JsonKind::Null) => Some(false),
        Some(JsonKind::Bool(flag)) => Some(flag),
        Some(JsonKind::Number(number)) if rules == Rules::Native => Some(number != "0"),
        Some(_) if rules == Rules::Native => Some(false),
        Some(_) => None,
    }
}

/// Shows a JSON number as text, as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> shows an `id` or a
/// `locator` number. An integer value, such as `5.0` or `1e3`, gives the
/// integer (`5`, `1000`). Pandoc keeps the integer in a 64-bit `Int`, so a
/// larger integer wraps (`2^64 + 1` gives `1`). Native mode shows an
/// integer of up to 39 digits as it is. Another number shows as Haskell
/// shows a `Double` (`0.1`, `1.5`). An integer does not go through a
/// `Double`, so that it stays exact.
fn number_text(number: &str, rules: Rules) -> Option<Text> {
    let Some(integer) = Integer::parse(number) else {
        let value = number
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())?;
        return Some(Text::new(weavon_ast::json::show_double(value)));
    };
    let mut out = Text::default();
    if rules == Rules::Native && integer.digits.len().saturating_add(integer.zeros) <= 39 {
        if integer.digits.is_empty() {
            out.push('0');
            return Some(out);
        }
        if integer.negative {
            out.push('-');
        }
        out.push_str(&integer.digits);
        for _ in 0..integer.zeros {
            out.push('0');
        }
        return Some(out);
    }
    let _ = write!(out, "{}", integer.wrapped());
    Some(out)
}

/// A JSON number with an integer value: `digits` followed by `zeros` zeros.
struct Integer {
    negative: bool,
    /// The significant digits, with no leading or trailing zero. The value
    /// zero has no digits.
    digits: String,
    zeros: usize,
}

impl Integer {
    /// Returns the integer value of a JSON number, or `None` when the value
    /// has a fraction.
    fn parse(number: &str) -> Option<Self> {
        let (negative, unsigned) = match number.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, number),
        };
        let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
            Some(at) => (unsigned.at(..at), unsigned.at(at + 1..)),
            None => (unsigned, ""),
        };
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        if !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let fraction = fraction.trim_end_matches('0');
        let mut joined = String::with_capacity(whole.len() + fraction.len());
        joined.push_str(whole);
        joined.push_str(fraction);
        let digits = joined.trim_start_matches('0');
        let significant = digits.trim_end_matches('0');
        let trailing = i64::try_from(digits.len() - significant.len()).ok()?;
        let exponent = exponent_value(exponent)?
            .saturating_sub(i64::try_from(fraction.len()).ok()?)
            .saturating_add(trailing);
        if significant.is_empty() {
            return Some(Self {
                negative,
                digits: String::new(),
                zeros: 0,
            });
        }
        Some(Self {
            negative,
            digits: significant.to_owned(),
            zeros: usize::try_from(exponent).ok()?,
        })
    }

    /// Returns the value modulo 2^64 as a 64-bit signed integer, as
    /// Haskell's `fromInteger` gives an `Int`.
    fn wrapped(&self) -> i64 {
        let mut value = 0u64;
        for digit in self.digits.bytes() {
            value = value.wrapping_mul(10).wrapping_add(u64::from(digit - b'0'));
        }
        // 10^64 is a multiple of 2^64, so more zeros give 0.
        for _ in 0..self.zeros.min(64) {
            value = value.wrapping_mul(10);
        }
        if self.negative {
            value = value.wrapping_neg();
        }
        i64::from_ne_bytes(value.to_ne_bytes())
    }
}

/// Returns the value of the exponent of a JSON number. A value that does
/// not fit in an `i64` saturates; the integer is then zero or too large
/// for an exact value in either case.
fn exponent_value(text: &str) -> Option<i64> {
    if text.is_empty() {
        return Some(0);
    }
    let (negative, digits) = match text.as_bytes()[0] {
        b'-' => (true, text.at(1..)),
        b'+' => (false, text.at(1..)),
        _ => (false, text),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let limit = i64::MAX / 4;
    let value = digits
        .parse::<i64>()
        .map_or(limit, |value| value.min(limit));
    Some(if negative { -value } else { value })
}

/// A CSL locator label: the term name, the short singular form and the
/// short plural form, in English.
const LABELS: &[(&str, &str, &str)] = &[
    ("book", "bk.", "bks."),
    ("chapter", "chap.", "chaps."),
    ("column", "col.", "cols."),
    ("figure", "fig.", "figs."),
    ("folio", "fol.", "fols."),
    ("line", "l.", "ll."),
    ("note", "n.", "nn."),
    ("number", "no.", "nos."),
    ("opus", "op.", "opp."),
    ("page", "p.", "pp."),
    ("paragraph", "para.", "paras."),
    ("part", "pt.", "pts."),
    ("section", "sec.", "secs."),
    ("verse", "v.", "vv."),
    ("volume", "vol.", "vols."),
];

/// Returns the CSL label of a locator term, for example `page` for `p.`,
/// `pp.`, `page` or `pages`.
fn label_of(word: &str) -> Option<&'static str> {
    weavon_ast::match_name! { word,
        "\u{a7}" | "\u{a7}\u{a7}" => return Some("section"),
        "\u{b6}" | "\u{b6}\u{b6}" => return Some("paragraph"),
        _ => {}
    }
    let lower = word.to_lowercase();
    LABELS.iter().find_map(|&(name, short, plural)| {
        let plural_name = lower.strip_suffix('s');
        (lower == name || lower == short || lower == plural || plural_name == Some(name))
            .then_some(name)
    })
}

/// Returns the short form of a CSL label for a locator: `p. 4` and
/// `pp. 4-6`. An unknown label stays as it is.
pub(crate) fn short_label<'a>(label: &'a str, locator: &str) -> &'a str {
    let plural = locator.contains(['-', '\u{2013}', ',', '&']);
    LABELS
        .iter()
        .find(|(name, ..)| *name == label)
        .map_or(label, |&(_, short, many)| if plural { many } else { short })
}

/// The locator of a citation suffix, split as Zotero stores it.
#[derive(Debug, PartialEq)]
pub(crate) struct Locator<'a> {
    pub(crate) label: Option<&'static str>,
    pub(crate) locator: Option<&'a str>,
    /// The rest of the suffix, after the locator.
    pub(crate) suffix: &'a str,
}

/// Splits the locator from the text of a citation suffix. For example,
/// `, p. 42, and more` gives the label `page`, the locator `42` and the
/// suffix `, and more`. A suffix with no locator stays as it is.
pub(crate) fn split_locator(suffix: &str) -> Locator<'_> {
    let none = Locator {
        label: None,
        locator: None,
        suffix,
    };
    let trimmed = suffix.trim_start();
    let (comma, text) = match trimmed.strip_prefix(',') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, trimmed),
    };
    let (first, after_first) = split_word(text);
    let (label, token, after) = match label_of(first) {
        Some(label) => {
            let (token, after) = split_word(after_first.trim_start());
            (Some(label), token, after)
        }
        None if comma && first.starts_with(|ch: char| ch.is_ascii_digit()) => {
            (None, first, after_first)
        }
        None => return none,
    };
    let first_part = token.trim_end_matches([',', ';']);
    if first_part.is_empty() {
        return none;
    }
    let start = suffix.len() - after.len() - token.len();
    let mut end = start + first_part.len();
    // A compound locator, such as `42, 45` or `42–45, 50`, stays together.
    // The punctuation after the locator starts the rest of the suffix.
    while let Some(next) = suffix.at(end..).strip_prefix(',') {
        let next = next.trim_start();
        let part = split_word(next).0.trim_end_matches([',', ';']);
        if !is_page_range(part) {
            break;
        }
        end = suffix.len() - next.len() + part.len();
    }
    Locator {
        label,
        locator: Some(suffix.at(start..end)),
        suffix: suffix.at(end..),
    }
}

/// Returns `true` for a number or a range of numbers, such as `45` or
/// `42–45`: a part of a compound locator.
fn is_page_range(part: &str) -> bool {
    part.starts_with(|ch: char| ch.is_ascii_digit())
        && part
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, '-' | '\u{2013}'))
}

/// Splits the first word, up to white space, from `text`.
fn split_word(text: &str) -> (&str, &str) {
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    text.split_at(end)
}

/// The text of one citation that the writer puts in a field.
pub(crate) struct CitationText<'a> {
    pub(crate) citation: &'a Citation,
    pub(crate) prefix: String,
    pub(crate) suffix: String,
}

/// The metadata key of the Zotero URIs of a reference. The native DOCX
/// reader keeps the `uris` of a citation item in its reference, and the
/// writer puts them back in the field.
pub(crate) const URIS_KEY: &str = "uris";

/// A reference of the `references` metadata field, for live citation
/// fields.
#[derive(Debug, Default)]
pub(crate) struct Source {
    /// The CSL JSON of the reference, as compact JSON. The writer puts it
    /// in the `itemData` of a citation item, so that Zotero and the DOCX
    /// reader get the reference.
    pub(crate) item_data: String,
    /// The Zotero URIs of the reference, from the `uris` key.
    pub(crate) uris: Vec<String>,
}

/// Returns each reference in the `references` metadata field, by `id`.
pub(crate) fn sources(meta: &Meta, context: &mut Context) -> HashMap<String, Source> {
    let mut out = HashMap::new();
    let Some(references) = meta.get("references") else {
        return out;
    };
    // The URIs are no CSL variable: they go in the item, not in `itemData`.
    let mut uris: HashMap<String, Vec<String>> = HashMap::new();
    let mut references = references.clone();
    if let MetaValue::MetaList(items) = &mut references {
        for item in items {
            let MetaValue::MetaMap(map) = item else {
                continue;
            };
            let Some(value) = map.remove(URIS_KEY) else {
                continue;
            };
            if let Some(id) = map.get("id").map(meta_text) {
                uris.entry(id.into_string())
                    .or_insert_with(|| uri_list(&value));
            }
        }
    }
    let mut doc = Pandoc::default();
    doc.meta.insert("references", references);
    let Some(Writer::Text(writer)) = weavon_citeproc::csljson::writer("csljson") else {
        return out;
    };
    let Ok(json) = writer.write(&doc, &WriterOptions::default(), context) else {
        return out;
    };
    let Ok(tape) = parse_value(&json, context.limits.max_nesting_depth) else {
        return out;
    };
    for item in tape.root().items() {
        if let Some(id) = item.lookup("id").and_then(|id| id.as_str()) {
            out.entry(id.to_owned()).or_insert_with(|| Source {
                item_data: item.to_compact_json(),
                uris: uris.remove(id).unwrap_or_default(),
            });
        }
    }
    out
}

/// Returns the plain text of a metadata value.
fn meta_text(value: &MetaValue) -> Text {
    match value {
        MetaValue::MetaString(text) => text.clone(),
        MetaValue::MetaInlines(inlines) => weavon_core::shared::stringify(inlines),
        _ => Text::default(),
    }
}

/// Returns the URIs of a `uris` metadata value: a list or one value.
fn uri_list(value: &MetaValue) -> Vec<String> {
    let values = match value {
        MetaValue::MetaList(values) => values.as_slice(),
        value => std::slice::from_ref(value),
    };
    values
        .iter()
        .map(|value| meta_text(value).into_string())
        .filter(|uri| !uri.is_empty())
        .collect()
}

/// Returns the URI of a reference with no Zotero URI, from its `id`.
fn local_uri(id: &str) -> String {
    let mut out = String::with_capacity(LOCAL_URI.len() + id.len());
    out.push_str(LOCAL_URI);
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Returns the largest number of bytes that [`encode`] can write. A JSON
/// string can be six times as long as its text (`\u0001`).
fn encoded_size(
    citation_id: &str,
    citations: &[CitationText<'_>],
    display: &str,
    sources: &HashMap<String, Source>,
) -> usize {
    let text = |value: &str| value.len().saturating_mul(6);
    let mut size = 256usize
        .saturating_add(SCHEMA.len())
        .saturating_add(text(citation_id))
        .saturating_add(text(display).saturating_mul(2));
    for item in citations {
        let id = item.citation.id.as_str();
        size = size
            .saturating_add(128)
            .saturating_add(text(id))
            .saturating_add(text(&item.prefix))
            .saturating_add(text(&item.suffix));
        size = match sources.get(id) {
            Some(source) => source
                .uris
                .iter()
                .fold(size.saturating_add(source.item_data.len()), |size, uri| {
                    size.saturating_add(8).saturating_add(text(uri))
                }),
            None => size
                .saturating_add(LOCAL_URI.len())
                .saturating_add(id.len().saturating_mul(3)),
        };
    }
    size
}

/// Returns the instruction of a Zotero citation field:
/// `ADDIN ZOTERO_ITEM CSL_CITATION {…}`. `sources` gives the CSL JSON and
/// the URIs of a reference, when the document has them. `display` is the
/// visible text of the citation. Returns `None`, and allocates no
/// instruction, when the instruction could be larger than `limit` bytes.
pub(crate) fn encode(
    citation_id: &str,
    citations: &[CitationText<'_>],
    display: &str,
    sources: &HashMap<String, Source>,
    limit: usize,
) -> Option<String> {
    if encoded_size(citation_id, citations, display, sources) > limit {
        return None;
    }
    let mut writer = JsonWriter::new();
    writer.object(|w| {
        w.field_str("citationID", citation_id);
        w.field("properties", |w| {
            w.object(|w| {
                w.field_str("formattedCitation", display)
                    .field_str("plainCitation", display)
                    .field("noteIndex", |w| {
                        w.i64(0);
                    });
            });
        });
        w.field("citationItems", |w| {
            w.array(|w| {
                for text in citations {
                    w.item(|w| {
                        w.object(|w| citation_item(w, text, sources));
                    });
                }
            });
        });
        w.field_str("schema", SCHEMA);
    });
    Some(weavon_ast::join_text!(
        "ADDIN ZOTERO_ITEM CSL_CITATION ",
        writer.into_string()
    ))
}

/// Writes the fields of one item of `citationItems`. Zotero reads
/// `uris.length` of each item, so each item has a `uris` array.
fn citation_item(w: &mut JsonWriter, text: &CitationText<'_>, sources: &HashMap<String, Source>) {
    let id = text.citation.id.as_str();
    let source = sources.get(id);
    w.field_str("id", id);
    w.field("uris", |w| {
        w.array(|w| match source.filter(|source| !source.uris.is_empty()) {
            Some(source) => {
                for uri in &source.uris {
                    w.item(|w| {
                        w.str(uri);
                    });
                }
            }
            None => {
                w.item(|w| {
                    w.str(&local_uri(id));
                });
            }
        });
    });
    if let Some(source) = source {
        w.field("itemData", |w| {
            w.raw(&source.item_data);
        });
    }
    let split = split_locator(&text.suffix);
    if let Some(locator) = split.locator {
        w.field_str("locator", locator);
        if let Some(label) = split.label {
            w.field_str("label", label);
        }
    }
    if !text.prefix.is_empty() {
        w.field_str("prefix", &text.prefix);
    }
    if !split.suffix.is_empty() {
        w.field_str("suffix", split.suffix);
    }
    match text.citation.mode {
        CitationMode::SuppressAuthor => {
            w.field("suppress-author", |w| {
                w.bool(true);
            });
        }
        CitationMode::AuthorInText => {
            w.field("author-only", |w| {
                w.bool(true);
            });
        }
        CitationMode::NormalCitation => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locators_split_from_the_suffix() {
        let cases = [
            (", p. 42", Some("page"), Some("42"), ""),
            (
                ", pp. 42-45, and more",
                Some("page"),
                Some("42-45"),
                ", and more",
            ),
            (
                ", chap. 3 and more",
                Some("chapter"),
                Some("3"),
                " and more",
            ),
            (" sec. 2", Some("section"), Some("2"), ""),
            (", 42", None, Some("42"), ""),
            (", and more", None, None, ", and more"),
            (" 42", None, None, " 42"),
            (", p.", None, None, ", p."),
            ("", None, None, ""),
            (", pp. 42, 45", Some("page"), Some("42, 45"), ""),
            (
                ", pp. 42\u{2013}45, 50, and more",
                Some("page"),
                Some("42\u{2013}45, 50"),
                ", and more",
            ),
            (", p. 42, 2nd ed.", Some("page"), Some("42"), ", 2nd ed."),
        ];
        for (suffix, label, locator, rest) in cases {
            assert_eq!(
                split_locator(suffix),
                Locator {
                    label,
                    locator,
                    suffix: rest
                },
                "{suffix:?}"
            );
        }
    }

    #[test]
    fn short_labels_follow_the_locator_count() {
        assert_eq!(short_label("page", "4"), "p.");
        assert_eq!(short_label("page", "4-6"), "pp.");
        assert_eq!(short_label("chapter", "3"), "chap.");
        assert_eq!(short_label("custom", "3"), "custom");
    }

    #[test]
    fn pandoc_rules_are_strict_and_case_sensitive() {
        let parse_pandoc = |json: &str| parse(json, 64, Rules::Pandoc);
        assert!(
            parse_pandoc(r#"addin ZOTERO_ITEM CSL_CITATION {"citationItems":[{"id":"a"}]}"#)
                .is_none()
        );
        assert!(parse_pandoc(r#"ADDIN ZOTERO_ITEM CSL_CITATION {"citationItems":[{"id":"a","suppress-author":1}]}"#).is_none());
        assert!(
            parse_pandoc(r#"ADDIN ZOTERO_ITEM CSL_CITATION {"citationItems":[{"id":"a"}]} x"#)
                .is_none()
        );
        assert!(
            parse_pandoc(
                r#"ADDIN ZOTERO_ITEM CSL_CITATION {"citationID":5,"citationItems":[{"id":"a"}]}"#
            )
            .is_none()
        );
        let items =
            parse_pandoc(r#" ADDIN  CSL_CITATION [{"id":1e3,"locator":0.1,"author-only":true}] "#)
                .unwrap();
        assert_eq!(items[0].id.as_str(), "1000");
        assert_eq!(items[0].locator.as_deref(), Some("0.1"));
        assert_eq!(items[0].mode, CitationMode::AuthorInText);
    }

    #[test]
    fn native_rules_accept_what_word_add_ins_write() {
        let items = parse(
            r#"addin csl_citation {"citationItems":[{"itemData":{"id":"b","type":"book"},"suppress-author":1}]} junk"#,
            64,
            Rules::Native,
        )
        .unwrap();
        assert_eq!(items[0].id.as_str(), "b");
        assert_eq!(items[0].mode, CitationMode::SuppressAuthor);
        assert!(
            parse(
                "ADDIN CSL_CITATION {\"citationItems\":[{\"id\":",
                64,
                Rules::Native
            )
            .is_none()
        );
        let deep = format!("ADDIN CSL_CITATION {}", "[".repeat(100) + &"]".repeat(100));
        assert!(parse(&deep, 64, Rules::Native).is_none());
        let large = format!(
            "ADDIN CSL_CITATION {{\"citationItems\":[{{\"id\":\"{}\"}}]}}",
            "a".repeat(MAX_INSTRUCTION_BYTES)
        );
        assert!(parse(&large, 64, Rules::Native).is_none());
    }

    #[test]
    fn integer_ids_stay_exact() {
        let pandoc = |number: &str| number_text(number, Rules::Pandoc).unwrap().into_string();
        // The values that <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> gives (oracle): an integer wraps in a 64-bit
        // `Int`, and another number is a `Double`.
        let cases = [
            ("9007199254740993", "9007199254740993"),
            ("12345678901234567890", "-6101065172474983726"),
            ("1e20", "7766279631452241920"),
            ("1e400", "0"),
            ("-9223372036854775809", "9223372036854775807"),
            ("-3", "-3"),
            ("-0", "0"),
            ("5.0", "5"),
            ("1.5e3", "1500"),
            ("0.5e1", "5"),
            ("12.5e-1", "1.25"),
            ("0.1", "0.1"),
            ("1e-400", "0.0"),
            ("1.00000000000000000001", "1.0"),
            ("12345678901234567.5", "1.2345678901234568e16"),
        ];
        for (number, expected) in cases {
            assert_eq!(pandoc(number), expected, "{number}");
        }
        let native = |number: &str| number_text(number, Rules::Native).unwrap().into_string();
        assert_eq!(native("9007199254740993"), "9007199254740993");
        assert_eq!(native("12345678901234567890"), "12345678901234567890");
        assert_eq!(native("-12e2"), "-1200");
        assert_eq!(native("-0.0"), "0");
        assert_eq!(native("1e400"), "0");
        let items = parse(
            r#"ADDIN CSL_CITATION {"citationItems":[{"id":9007199254740993}]}"#,
            64,
            Rules::Pandoc,
        )
        .unwrap();
        assert_eq!(items[0].id.as_str(), "9007199254740993");
    }

    fn cite(id: &str) -> Citation {
        Citation {
            id: id.into(),
            prefix: Vec::new(),
            suffix: Vec::new(),
            mode: CitationMode::NormalCitation,
            note_num: 0,
            hash: 0,
        }
    }

    fn sources(entries: &[(&str, &str, &[&str])]) -> HashMap<String, Source> {
        entries
            .iter()
            .map(|(id, data, uris)| {
                (
                    (*id).to_owned(),
                    Source {
                        item_data: (*data).to_owned(),
                        uris: uris.iter().map(|uri| (*uri).to_owned()).collect(),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn each_written_item_has_uris() {
        let citations = [cite("a"), cite("b c")];
        let texts: Vec<_> = citations
            .iter()
            .map(|citation| CitationText {
                citation,
                prefix: String::new(),
                suffix: String::new(),
            })
            .collect();
        let known = sources(&[(
            "a",
            r#"{"id":"a","type":"book"}"#,
            &["http://zotero.org/users/1/items/AAA"],
        )]);
        let instruction = encode("x", &texts, "(A)", &known, usize::MAX).unwrap();
        let items = parse(&instruction, 64, Rules::Native).unwrap();
        assert_eq!(items[0].uris, ["http://zotero.org/users/1/items/AAA"]);
        assert_eq!(
            items[1].uris,
            ["http://zotero.org/users/local/weavon/items/b%20c"]
        );
        assert!(items[0].item_data.is_some());
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> rules do not read the URIs.
        let items = parse(&instruction, 64, Rules::Pandoc).unwrap();
        assert!(items[0].uris.is_empty());
    }

    #[test]
    fn encode_checks_the_size_before_it_writes() {
        let data = format!(r#"{{"id":"a","title":"{}"}}"#, "t".repeat(10_000));
        let known = sources(&[("a", &data, &[])]);
        let citation = cite("a");
        let texts: Vec<_> = (0..100)
            .map(|_| CitationText {
                citation: &citation,
                prefix: String::new(),
                suffix: String::new(),
            })
            .collect();
        assert!(encode("x", &texts, "(A)", &known, 500_000).is_none());
        assert!(encode("x", &texts, "(A)", &known, 2_000_000).is_some());
    }
}
